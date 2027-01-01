//! The borderless WebView2 window (port of MainForm.cs). The same ui.html runs unchanged: a small shim provides
//! the window.pywebview.api / pywebviewready interface the page was written for, over wry's IPC channel.

use crate::api::{self, Ctx};
use crate::{data, json, win};
use serde_json::Value;
use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::windows::WindowBuilderExtWindows;
use tao::window::WindowBuilder;
use wry::WebViewBuilder;

/// Work the event loop performs on the UI thread, posted from the IPC handler / worker threads.
enum UserEvent {
    Eval(String),
    Win(String),
    /// Pinwheel AI's side panel: where to show it (x, y, width, height), None to hide it, and whether to load it again.
    Side(Option<[f64; 4]>, bool),
}

// The page calls window.pywebview.api.<name>(...) and waits for the answer; mousedown on a
// .pywebview-drag-region moves the window (double-click maximizes), like pywebview's frameless mode.
const SHIM: &str = r#"
(() => {
  let n = 0; const wait = {};
  window.__ank1_reply = (d) => {
    const w = wait[d.id]; if (!w) return; delete wait[d.id];
    if ('e' in d) w[1](new Error(d.e)); else w[0](d.r);
  };
  window.pywebview = { api: new Proxy({}, { get: (_, m) => (...a) => new Promise((ok, bad) => {
    const id = ++n; wait[id] = [ok, bad]; window.ipc.postMessage(JSON.stringify({ id, m, a })); }) }) };
  document.addEventListener('mousedown', e => {
    if (e.button !== 0 || !e.target.closest || !e.target.closest('.pywebview-drag-region')) return;
    window.ipc.postMessage(JSON.stringify({ sys: e.detail === 2 ? 'max' : 'drag' }));
  }, true);
  window.addEventListener('DOMContentLoaded', () => {
    window.ipc.postMessage(JSON.stringify({ sys: 'ready' }));   // the page is laid out: reveal the window (no white flash)
    setTimeout(() => window.dispatchEvent(new Event('pywebviewready')), 0);
  });
})();
"#;

fn page_arg(args: &[String]) -> String {
    args.iter().position(|a| a == "--page").and_then(|i| args.get(i + 1)).cloned().unwrap_or_default()
}

fn jstr(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

pub fn run(mini: bool, args: &[String]) {
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    // the setup is a small window of one size
    let setup = crate::setup::active();
    let (size, least) = if setup { (crate::setup::SIZE, crate::setup::SIZE) } else { ((1240.0, 800.0), (1020.0, 660.0)) };
    let window = WindowBuilder::new()
        .with_title("Ank1 Toolkit · Free beta")
        .with_decorations(false)
        .with_undecorated_shadow(true) // drop shadow + native edge resize on a borderless window
        .with_min_inner_size(LogicalSize::new(least.0, least.1))
        .with_inner_size(LogicalSize::new(size.0, size.1))
        .with_resizable(!setup)
        // the icon compiled into the exe (resource 1): title/taskbar small icon, and the big one Alt+Tab shows
        .with_window_icon(exe_icon(None))
        .with_taskbar_icon(exe_icon(Some(64)))
        .with_visible(false) // stay hidden until the page is laid out, so no white flash is ever shown
        .build(&event_loop)
        .expect("window");
    if setup {
        window.set_title(crate::setup::title());
    } else {
        fit_to_screen(&window);
    }
    center(&window);
    dark_background(&window);
    round_corners(&window);

    // Fallback: reveal the window after 3 s even if the page never signals readiness.
    let show_proxy = proxy.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(3));
        let _ = show_proxy.send_event(UserEvent::Win("show".into()));
    });

    // Each page call runs on a worker thread (registry/PowerShell are slow); the reply is posted back as an Eval.
    let ipc_proxy = proxy.clone();
    let ipc = move |req: wry::http::Request<String>| {
        let body = req.into_body();
        let v = json::parse(&body);
        if let Some(Value::String(sys)) = v.get("sys") {
            if sys == "side" {
                let n = |k: &str| v.get(k).and_then(Value::as_f64).unwrap_or(0.0);
                let on = v.get("on").and_then(Value::as_bool).unwrap_or(false);
                let r = on.then(|| [n("x"), n("y"), n("w"), n("h")]);
                let _ = ipc_proxy.send_event(UserEvent::Side(r, v.get("reload").and_then(Value::as_bool).unwrap_or(false)));
                return;
            }
            let cmd = match sys.as_str() {
                "max" if crate::setup::active() => "drag",
                "max" => "max",
                "soft" => "soft",
                "ready" => "show",
                _ => "drag",
            };
            let _ = ipc_proxy.send_event(UserEvent::Win(cmd.into()));
            return;
        }
        let id = v.get("id").cloned().unwrap_or(Value::Null);
        let name = json::to_s(v.get("m").unwrap_or(&Value::Null));
        let a = json::arr(v.get("a").unwrap_or(&Value::Null));
        let p = ipc_proxy.clone();
        std::thread::spawn(move || {
            let ev = p.clone();
            let ctx = Ctx {
                log: Box::new({
                    let ev = ev.clone();
                    move |m: &str, k: &str| {
                        let _ = ev.send_event(UserEvent::Eval(format!("ui.log({},{})", jstr(m), jstr(k))));
                    }
                }),
                js: Box::new({
                    let ev = ev.clone();
                    move |code: &str| {
                        let _ = ev.send_event(UserEvent::Eval(code.to_string()));
                    }
                }),
                win_cmd: Box::new({
                    let ev = ev.clone();
                    move |c: &str| {
                        let _ = ev.send_event(UserEvent::Win(c.to_string()));
                    }
                }),
                copy: Box::new(|t: &str| win::set_clipboard(t)),
            };
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                #[cfg(feature = "shots")]
                if crate::shots::active() {
                    return crate::shots::call(&ctx, &name, &a);
                }
                if crate::setup::active() {
                    return crate::setup::call(&ctx, &name, &a);
                }
                // until this PC's licence is confirmed the page may only read (see license.rs)
                #[cfg(feature = "license")]
                if !crate::license::allowed(&name) {
                    return serde_json::json!({ "ok": false, "error": "Activate this PC first: sign in with the email you bought the toolkit with." });
                }
                api::call(&ctx, &name, &a)
            }));
            let reply = match r {
                Ok(val) => serde_json::json!({ "id": id, "r": val }),
                Err(_) => serde_json::json!({ "id": id, "e": "internal error" }),
            };
            let _ = p.send_event(UserEvent::Eval(format!("window.__ank1_reply({})", json::dump(&reply))));
        });
    };

    let devtools = args.iter().any(|a| a == "--devtools");
    // WebView2 keeps its cache in %LOCALAPPDATA%\Ank1Toolkit\WebView2, not in a folder next to the exe,
    // so the exe stays a single file wherever it is.
    let mut web_context = wry::WebContext::new(Some(if setup {
        std::env::temp_dir().join("Ank1ToolkitSetup") // its own, so it opens next to a running toolkit and can remove that folder
    } else {
        std::path::PathBuf::from(format!("{}\\WebView2", win::local_data()))
    }));
    // Right after an update or a quick restart the last window may still be closing, and WebView2 refuses the folder that
    // one holds: try again for a few seconds instead of ending without a word
    let mut tries = 0;
    let webview = loop {
    let built = WebViewBuilder::new(&window)
        .with_web_context(&mut web_context)
        // the page is served from ank1://localhost/ (http://ank1.localhost/ in WebView2) so its relative
        // appicons/*.png links resolve to the logos embedded in the exe
        .with_custom_protocol("ank1".into(), serve)
        .with_url("ank1://localhost/")
        .with_initialization_script(SHIM)
        // --page "<name>" opens that page first (used to take screenshots of a tool page)
        .with_initialization_script(&format!("window.__ank1_start = {}; window.__ank1_demo = {};", jstr(&page_arg(args)), args.iter().any(|a| a == "--demo")))
        .with_ipc_handler(ipc.clone())
        .with_background_color((17, 18, 20, 255))
        .with_devtools(devtools)
        .build();
        match built {
            Ok(w) => break w,
            Err(_) if tries < 20 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(400));
            }
            Err(e) => {
                no_window(&e.to_string());
                return;
            }
        }
    };

    #[cfg(feature = "shots")]
    if crate::shots::active() {
        let (js, w) = (proxy.clone(), proxy.clone());
        crate::shots::drive(move |c| drop(js.send_event(UserEvent::Eval(c))), move |c| drop(w.send_event(UserEvent::Win(c))));
    }

    let fade_proxy = proxy.clone();
    let hwnd: isize = {
        use tao::platform::windows::WindowExtWindows;
        window.hwnd()
    };
    let (mut closing, mut minimised) = (false, false);
    let mut side: Option<wry::WebView> = None; // Pinwheel AI's side panel, made the first time it is opened
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::NewEvents(StartCause::Init) => {}
            Event::UserEvent(UserEvent::Eval(js)) => {
                let _ = webview.evaluate_script(&js);
            }
            Event::UserEvent(UserEvent::Side(rect, reload)) => {
                if reload {
                    side = None;
                }
                match rect {
                    Some([x, y, w, h]) if w > 1.0 && h > 1.0 => {
                        let bounds = wry::Rect { position: tao::dpi::LogicalPosition::new(x, y).into(), size: LogicalSize::new(w, h).into() };
                        if side.is_none() {
                            side = side_panel(&window, &mut web_context, bounds);
                        }
                        if let Some(s) = &side {
                            let _ = s.set_bounds(bounds);
                            let _ = s.set_visible(true);
                        }
                    }
                    _ => {
                        if let Some(s) = &side {
                            let _ = s.set_visible(false); // kept, so the chat is still there next time
                        }
                    }
                }
            }
            Event::UserEvent(UserEvent::Win(c)) => match c.as_str() {
                // opening, closing and minimising fade like on macOS; the page scales at the same time (data-win in the pages)
                "show" => {
                    if !window.is_visible() {
                        let soft = motion();
                        if soft {
                            alpha(&window, Some(0));
                            let _ = webview.evaluate_script(&win_state("open"));
                        }
                        window.set_visible(true);
                        window.set_focus();
                        if soft {
                            fade(&fade_proxy, 0, 255, 200, "solid");
                        }
                    }
                }
                c if c.starts_with("alpha:") => alpha(&window, c[6..].parse().ok()),
                "solid" => {
                    alpha(&window, None);
                    system_motion(&window, true);
                }
                "min" if motion() && !minimised => drop(effect(&fade_proxy, move |send| {
                    let shot = crate::genie::shoot(hwnd);
                    if let Some(s) = &shot {
                        crate::genie::genie(s, false, || send("alpha:0"), || {});
                    }
                    *LAST.lock().unwrap() = shot;
                    send("min-now");
                })),
                "min" => window.set_minimized(true),
                "min-now" => {
                    // still see-through: it comes back out of the taskbar the same way. Watched from its own thread, because
                    // Windows does not always tell a window that it was brought back
                    system_motion(&window, false);
                    window.set_minimized(true);
                    minimised = true;
                    let p = fade_proxy.clone();
                    std::thread::spawn(move || {
                        while iconic(hwnd) {
                            std::thread::sleep(std::time::Duration::from_millis(30));
                        }
                        let _ = p.send_event(UserEvent::Win("back".into()));
                    });
                }
                "back" => {
                    if minimised {
                        minimised = false;
                        let plays = effect(&fade_proxy, move |send| {
                            if let Some(s) = LAST.lock().unwrap().take() {
                                crate::genie::genie(&s, true, || {}, || send("solid"));
                            }
                        });
                        if !plays {
                            alpha(&window, None); // another effect is still running: never stay invisible
                        }
                    }
                }
                "soft" if motion() => drop(effect(&fade_proxy, move |_| crate::genie::soften(hwnd))),
                "soft" => {}
                "close" if motion() => {
                    if !closing {
                        closing = true;
                        let _ = webview.evaluate_script(&win_state("close"));
                        fade(&fade_proxy, 255, 0, 170, "close-now");
                    }
                }
                "max" if motion() => drop(effect(&fade_proxy, move |send| {
                    crate::genie::zoom(hwnd, || { send("alpha:0"); send("max-now") }, || send("solid"));
                })),
                "max" | "max-now" => {
                    if c == "max-now" {
                        system_motion(&window, false);
                    }
                    window.set_maximized(!window.is_maximized());
                }
                "drag" => {
                    let _ = window.drag_window();
                }
                "close" | "close-now" => {
                    window.set_visible(false); // hide first: tearing WebView2 down in a visible window flashes white
                    #[cfg(feature = "license")]
                    if !crate::setup::active() {
                        crate::license::release();
                    } // free the licence for the next start
                    *control_flow = ControlFlow::Exit;
                }
                #[cfg(feature = "shots")]
                "shot-size" => {
                    use tao::platform::windows::WindowExtWindows;
                    window.set_visible(true);
                    crate::shots::size(window.hwnd());
                    let _ = webview.zoom(crate::shots::ZOOM as f64);
                }
                #[cfg(feature = "shots")]
                c if c.starts_with("shot|") => {
                    use tao::platform::windows::WindowExtWindows;
                    crate::shots::capture(window.hwnd(), &c[5..]);
                }
                _ => {}
            },
            // Alt+F4 or the taskbar: the same way out as the red button
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                let _ = fade_proxy.send_event(UserEvent::Win("close".into()));
            }
            _ => {}
        }
    });
}

/// A second web view inside the window that shows Pinwheel AI. It has no IPC handler, so nothing in it can call the
/// toolkit, and it stays on Pinwheel's own address: web links open in the user's browser.
/// Marks what is asked in the side panel, so Pinwheel answers about the toolkit only (tasks/pinwheel-toolkit.txt).
/// His own window, opened from the Pinwheel AI page, is not marked and stays the full assistant.
const PANEL_MARK: &str = r#"(() => {
  // the toolkit asked for its own sign-in already, so Pinwheel's is not asked for in here
  try { sessionStorage.setItem("without", "yes"); } catch (e) {}
  const send = window.fetch; window.fetch = (url, how) => {
  const at = /\/api\/(chat|retry|launch)$/.exec(String(url));
  if (at && how && typeof how.body === "string") try {
    how = { ...how, body: JSON.stringify({ ...JSON.parse(how.body), toolkit: true }) };
    if (at[1] === "launch") url = String(url).replace(/launch$/, "chat");
  } catch (e) {}
  return send.call(window, url, how); }; })();"#;

fn side_panel(window: &tao::window::Window, context: &mut wry::WebContext, bounds: wry::Rect) -> Option<wry::WebView> {
    let url = crate::pinwheel::panel_url()?;
    let outside = |u: &str| {
        if (u.starts_with("https://") || u.starts_with("http://127.0.0.1:")) && u.chars().all(|c| c.is_ascii_graphic() && c != '"') {
            crate::win::open_url(u);
        }
    };
    WebViewBuilder::new_as_child(window)
        .with_web_context(context)
        .with_bounds(bounds)
        .with_url(url)
        .with_initialization_script(PANEL_MARK)
        .with_background_color((17, 18, 20, 255))
        .with_navigation_handler(move |u: String| {
            let stay = u.starts_with(crate::pinwheel::PANEL_ORIGIN);
            if !stay {
                outside(&u);
            }
            stay
        })
        .with_new_window_req_handler(move |u: String| {
            outside(&u);
            false
        })
        .with_devtools(false)
        .build()
        .ok()
}

/// Answers the page's requests: "/" is the UI, "/appicons/<id>.png" a catalog logo; anything else is 404.
fn serve(req: wry::http::Request<Vec<u8>>) -> wry::http::Response<std::borrow::Cow<'static, [u8]>> {
    use std::borrow::Cow;
    let path = req.uri().path().trim_start_matches('/').to_string();
    let (status, mime, body): (u16, &str, Cow<'static, [u8]>) = if path.is_empty() || path == "index.html" {
        (200, "text/html; charset=utf-8", Cow::Borrowed(if crate::setup::active() { data::SETUP_HTML } else { data::UI_HTML }.as_bytes()))
    } else if let Some(png) = path.strip_prefix("appicons/").and_then(data::app_icon) {
        (200, "image/png", Cow::Borrowed(png))
    } else {
        (404, "text/plain", Cow::Borrowed(b"not found".as_slice()))
    };
    wry::http::Response::builder().status(status).header("Content-Type", mime).header("Cache-Control", "max-age=86400").body(body).unwrap()
}

/// Paint the window's own background in the app colour. Windows fills an unpainted window with the class
/// brush (white by default) for a frame or two before WebView2 draws: that is the white blink.
fn dark_background(window: &tao::window::Window) {
    use tao::platform::windows::WindowExtWindows;
    use windows::Win32::Foundation::{COLORREF, HWND};
    use windows::Win32::Graphics::Gdi::{CreateSolidBrush, InvalidateRect};
    use windows::Win32::UI::WindowsAndMessaging::{SetClassLongPtrW, GCLP_HBRBACKGROUND};
    let hwnd = HWND(window.hwnd() as *mut _);
    unsafe {
        let brush = CreateSolidBrush(COLORREF(0x0014_1211)); // RGB(17, 18, 20) as 0x00BBGGRR
        SetClassLongPtrW(hwnd, GCLP_HBRBACKGROUND, brush.0 as isize);
        let _ = InvalidateRect(hwnd, None, true);
    }
}

/// Round window corners with a fine outline, drawn by Windows 11 itself (square again when maximised). Windows 10 ignores it.
fn round_corners(window: &tao::window::Window) {
    use tao::platform::windows::WindowExtWindows;
    use windows::Win32::Foundation::{COLORREF, HWND};
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
    let hwnd = HWND(window.hwnd() as _);
    let line = COLORREF(0x003a_3330); // RGB(48, 51, 58) as 0x00BBGGRR
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &DWMWCP_ROUND as *const _ as *const _, 4);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &line as *const _ as *const _, 4);
    }
}

fn exe_icon(size: Option<u32>) -> Option<tao::window::Icon> {
    use tao::platform::windows::IconExtWindows;
    tao::window::Icon::from_resource(1, size.map(|n| tao::dpi::PhysicalSize::new(n, n))).ok()
}

/// Big Windows scaling (125-200 %, "make everything bigger") or a small laptop screen leaves fewer logical pixels
/// than the window wants: 1366x768 at 125 % is only 1093x614. The fixed minimum of 1020x660 then pushed the bottom of
/// the app under the taskbar with no way to shrink it. The minimum and starting size now never exceed the screen.
/// Whether windows may move: not while taking pictures, and not when Windows' own animations are switched off.
fn motion() -> bool {
    use windows::Win32::Foundation::BOOL;
    use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};
    #[cfg(feature = "shots")]
    if crate::shots::active() {
        return false;
    }
    let mut on = BOOL(1);
    let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) }.is_ok();
    !ok || on.as_bool()
}

static LAST: std::sync::Mutex<Option<crate::genie::Shot>> = std::sync::Mutex::new(None);
static PLAYING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Runs one window effect on its own thread; a second one waits for nobody and is left out. Whatever happens in it, the
/// window is made solid again at the end (unless it is in the taskbar now).
fn effect(proxy: &tao::event_loop::EventLoopProxy<UserEvent>, run: impl FnOnce(&dyn Fn(&str)) + Send + 'static) -> bool {
    use std::sync::atomic::Ordering::SeqCst;
    if PLAYING.swap(true, SeqCst) {
        return false;
    }
    let p = proxy.clone();
    std::thread::spawn(move || {
        let last = std::cell::RefCell::new(String::new());
        let send = |c: &str| {
            *last.borrow_mut() = c.to_string();
            let _ = p.send_event(UserEvent::Win(c.into()));
        };
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&send)));
        if last.borrow().as_str() != "min-now" {
            send("solid");
        }
        PLAYING.store(false, SeqCst);
    });
    true
}

fn iconic(hwnd: isize) -> bool {
    use windows::Win32::Foundation::HWND;
    unsafe { windows::Win32::UI::WindowsAndMessaging::IsIconic(HWND(hwnd as _)).as_bool() }
}

/// Windows' own animation for minimising and maximising: off while ours plays, so there are never two.
fn system_motion(window: &tao::window::Window, on: bool) {
    use tao::platform::windows::WindowExtWindows;
    use windows::Win32::Foundation::{BOOL, HWND};
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED};
    let off = BOOL(!on as i32);
    unsafe {
        let _ = DwmSetWindowAttribute(HWND(window.hwnd() as _), DWMWA_TRANSITIONS_FORCEDISABLED, &off as *const _ as *const _, 4);
    }
}

/// Tells the page what its window is doing; "" ends it.
fn win_state(what: &str) -> String {
    format!("document.documentElement.dataset.win={}", jstr(what))
}

/// How see-through the whole window is; None makes it an ordinary solid window again.
fn alpha(window: &tao::window::Window, a: Option<u8>) {
    use tao::platform::windows::WindowExtWindows;
    use windows::Win32::Foundation::{COLORREF, HWND};
    use windows::Win32::UI::WindowsAndMessaging::*;
    let h = HWND(window.hwnd() as _);
    unsafe {
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        if ex & WS_EX_LAYERED.0 as isize == 0 {
            if a.is_none() {
                return;
            }
            SetWindowLongPtrW(h, GWL_EXSTYLE, ex | WS_EX_LAYERED.0 as isize);
        }
        let _ = SetLayeredWindowAttributes(h, COLORREF(0), a.unwrap_or(255), LWA_ALPHA);
        if a.is_none() {
            SetWindowLongPtrW(h, GWL_EXSTYLE, ex & !(WS_EX_LAYERED.0 as isize));
        }
    }
}

/// Fades the window from one alpha to another, then sends `then`.
fn fade(proxy: &tao::event_loop::EventLoopProxy<UserEvent>, from: u8, to: u8, ms: u64, then: &'static str) {
    let p = proxy.clone();
    std::thread::spawn(move || {
        let t0 = std::time::Instant::now();
        loop {
            let x = (t0.elapsed().as_secs_f32() * 1000.0 / ms as f32).min(1.0);
            let e = x * x * (3.0 - 2.0 * x);
            let _ = p.send_event(UserEvent::Win(format!("alpha:{}", (from as f32 + (to as f32 - from as f32) * e) as u8)));
            if x >= 1.0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        let _ = p.send_event(UserEvent::Win(then.into()));
    });
}

/// WebView2 is missing or broken: say so, instead of a program that seems to do nothing.
fn no_window(why: &str) {
    use windows::core::HSTRING;
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR};
    let text = format!("The window could not be opened. Restart the PC and try again. If it stays like this, install Microsoft Edge WebView2.\n\n{why}");
    unsafe { MessageBoxW(None, &HSTRING::from(text), &HSTRING::from("Ank1 Toolkit"), MB_ICONERROR) };
}

fn fit_to_screen(window: &tao::window::Window) {
    let Some(mon) = window.current_monitor() else { return };
    let scale = mon.scale_factor().max(1.0);
    let (lw, lh) = (mon.size().width as f64 / scale, mon.size().height as f64 / scale);
    let (aw, ah) = ((lw - 24.0).max(640.0), (lh - 72.0).max(420.0)); // room for the taskbar and the window edge
    window.set_min_inner_size(Some(LogicalSize::new(1020.0_f64.min(aw), 660.0_f64.min(ah))));
    window.set_inner_size(LogicalSize::new(1240.0_f64.min(aw), 800.0_f64.min(ah)));
}

fn center(window: &tao::window::Window) {
    if let Some(mon) = window.current_monitor() {
        let ms = mon.size();
        let ws = window.outer_size();
        let x = mon.position().x + ((ms.width as i32 - ws.width as i32) / 2).max(0);
        let y = mon.position().y + ((ms.height as i32 - ws.height as i32) / 2).max(0);
        window.set_outer_position(tao::dpi::PhysicalPosition::new(x, y));
    }
}
