//! The macOS window effects Windows does not have: the "genie" that pours a window into the taskbar and back out, the
//! smooth change to full size, and a soft cross-fade. A picture of the window is drawn on a see-through layer above
//! everything, bent a little more in every frame, while the real window is hidden (window.rs) behind it.
use rayon::prelude::*;
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::UI::WindowsAndMessaging::*;

/// A picture of a window: where it was and its pixels (BGRX, top row first).
#[derive(Clone)]
pub struct Shot {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    px: Vec<u32>,
}

pub fn shoot(hwnd: isize) -> Option<Shot> {
    unsafe {
        let h = HWND(hwnd as _);
        let mut r = RECT::default();
        GetWindowRect(h, &mut r).ok()?;
        let (w, ht) = (r.right - r.left, r.bottom - r.top);
        if w < 50 || ht < 50 {
            return None;
        }
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(screen);
        let (bmp, bits) = canvas(dc, w, ht)?;
        let old = SelectObject(dc, bmp);
        let ok = PrintWindow(h, dc, PRINT_WINDOW_FLAGS(2)).as_bool(); // with the web page in it
        let px = std::slice::from_raw_parts(bits, (w * ht) as usize).iter().map(|p| p | 0xFF00_0000).collect();
        SelectObject(dc, old);
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        ok.then_some(Shot { x: r.left, y: r.top, w, h: ht, px })
    }
}

unsafe fn canvas(dc: HDC, w: i32, h: i32) -> Option<(HBITMAP, *mut u32)> {
    let bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
    let mut bits = std::ptr::null_mut();
    let b = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
    Some((b, bits as *mut u32))
}

/// The see-through layer. It takes no clicks and no focus and has no taskbar button.
struct Layer {
    hwnd: HWND,
    screen: HDC,
    dc: HDC,
    bmp: HBITMAP,
    bits: *mut u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}
impl Layer {
    fn new(x: i32, y: i32, w: i32, h: i32) -> Option<Layer> {
        unsafe {
            let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let hwnd = CreateWindowExW(ex, w!("STATIC"), w!(""), WS_POPUP, x, y, w, h, None, None, None, None).ok()?;
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(screen);
            let Some((bmp, bits)) = canvas(dc, w, h) else {
                let _ = DestroyWindow(hwnd);
                return None;
            };
            SelectObject(dc, bmp);
            Some(Layer { hwnd, screen, dc, bmp, bits, x, y, w, h })
        }
    }
    fn pixels(&mut self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) }
    }
    fn present(&self, alpha: u8) {
        unsafe {
            let bf = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: AC_SRC_ALPHA as u8 };
            let _ = UpdateLayeredWindow(self.hwnd, self.screen, Some(&POINT { x: self.x, y: self.y }), Some(&SIZE { cx: self.w, cy: self.h }), self.dc, Some(&POINT::default()), COLORREF(0), Some(&bf), ULW_ALPHA);
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let mut m = MSG::default();
            while PeekMessageW(&mut m, self.hwnd, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&m);
            }
        }
    }
}
impl Drop for Layer {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bmp);
            ReleaseDC(None, self.screen);
        }
    }
}

/// Draws frames until `ms` have passed, about one per screen refresh; the last one is always exactly at the end.
fn play(ms: u64, mut frame: impl FnMut(f32)) {
    let t0 = Instant::now();
    loop {
        let t = (t0.elapsed().as_secs_f32() * 1000.0 / ms as f32).min(1.0);
        frame(t);
        if t >= 1.0 {
            return;
        }
        std::thread::sleep(Duration::from_millis(3));
    }
}
fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// The screen a window is on, and the middle of that screen's taskbar, where the window pours into.
fn places(s: &Shot) -> (RECT, f32, f32) {
    unsafe {
        let mon = MonitorFromPoint(POINT { x: s.x + s.w / 2, y: s.y + s.h / 2 }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let m = mi.rcMonitor;
        (m, (m.left + m.right) as f32 / 2.0, (mi.rcWork.bottom.min(m.bottom) as f32 + m.bottom as f32) / 2.0)
    }
}

/// The genie. `back`: out of the taskbar instead of into it. `covered` is called when the layer hides the window's place,
/// `arrived` when the last picture is up and the real window may show below it.
pub fn genie(s: &Shot, back: bool, covered: impl FnOnce(), arrived: impl FnOnce()) -> bool {
    let (m, tx, ty) = places(s);
    let (x0, x1) = (s.x.min(tx as i32 - 40).max(m.left), (s.x + s.w).max(tx as i32 + 40).min(m.right));
    let (y0, y1) = (s.y.max(m.top), m.bottom);
    if x1 - x0 < 50 || y1 - y0 < 50 || ty <= s.y as f32 + 60.0 {
        covered();
        return false;
    }
    let Some(mut l) = Layer::new(x0, y0, x1 - x0, y1 - y0) else {
        covered();
        return false;
    };
    let mut draw = |l: &mut Layer, t: f32| {
        // first the lower end reaches for the taskbar and the sides bend, then the window runs down through the neck
        let (bend, run) = (smooth(t / 0.5), smooth((t - 0.22) / 0.78));
        let top = mix(s.y as f32, ty, run);
        let bottom = mix((s.y + s.h) as f32, ty, bend).max(top + 1.0);
        let (sl, sr, sy) = (s.x as f32, (s.x + s.w) as f32, s.y as f32);
        let w = l.w as usize;
        l.pixels().par_chunks_mut(w).enumerate().for_each(|(row, out)| {
            out.fill(0);
            let y = (y0 + row as i32) as f32 + 0.5;
            if y < top || y >= bottom {
                return;
            }
            let v = ((y - top) / (bottom - top) * s.h as f32) as usize;
            let neck = smooth((y - sy) / (ty - sy)) * bend;
            let (a, b) = (mix(sl, tx - 22.0, neck), mix(sr, tx + 22.0, neck));
            let src = &s.px[v.min(s.h as usize - 1) * s.w as usize..][..s.w as usize];
            let step = s.w as f32 / (b - a).max(1.0);
            let from = (a.ceil() as i32 - x0).max(0);
            let to = (b.floor() as i32 - x0).min(w as i32);
            let mut u = ((from + x0) as f32 + 0.5 - a) * step;
            for p in &mut out[from as usize..to.max(from) as usize] {
                *p = src[(u as usize).min(src.len() - 1)];
                u += step;
            }
        });
    };
    draw(&mut l, if back { 1.0 } else { 0.0 });
    l.present(255);
    covered();
    play(if back { 440 } else { 540 }, |t| {
        draw(&mut l, if back { 1.0 - t } else { t });
        l.present(255);
    });
    arrived();
    if back {
        settle(&l, 60);
    }
    true
}

/// The real window is back underneath: hold the last picture a moment, so nothing flickers while it draws itself.
fn settle(l: &Layer, ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
    play(90, |t| l.present(255 - (t * 255.0) as u8));
}

/// From one size to another: the old picture grows into the new one. `change` changes the real window behind the layer and
/// `show` makes it visible again.
pub fn zoom(hwnd: isize, change: impl FnOnce(), show: impl FnOnce()) {
    let Some(a) = shoot(hwnd) else {
        change();
        return show();
    };
    let (m, ..) = places(&a);
    let Some(mut l) = Layer::new(m.left, m.top, m.right - m.left, m.bottom - m.top) else {
        change();
        return show();
    };
    let draw = |l: &mut Layer, b: Option<&Shot>, t: f32| {
        let e = 1.0 - (1.0 - t).powi(3);
        let to = b.unwrap_or(&a);
        let (x, y) = (mix(a.x as f32, to.x as f32, e) - m.left as f32, mix(a.y as f32, to.y as f32, e) - m.top as f32);
        let (w, h) = (mix(a.w as f32, to.w as f32, e), mix(a.h as f32, to.h as f32, e));
        let k = (smooth(t * 1.4) * 256.0) as u32;
        let lw = l.w as usize;
        l.pixels().par_chunks_mut(lw).enumerate().for_each(|(row, out)| {
            out.fill(0);
            let v = (row as f32 + 0.5 - y) / h;
            if !(0.0..1.0).contains(&v) {
                return;
            }
            let line = |s: &Shot| (v * s.h as f32) as usize * s.w as usize;
            let (la, lb) = (line(&a), line(to));
            let (from, end) = (x.max(0.0) as usize, ((x + w) as usize).min(lw));
            for (i, p) in out[from.min(end)..end].iter_mut().enumerate() {
                let u = ((from + i) as f32 + 0.5 - x) / w;
                let at = |s: &Shot, l: usize| s.px[l + ((u * s.w as f32) as usize).min(s.w as usize - 1)];
                let (ca, cb) = (at(&a, la), at(to, lb));
                let mixed = |sh: u32| (((ca >> sh & 255) * (256 - k) + (cb >> sh & 255) * k) >> 8) << sh;
                *p = 0xFF00_0000 | mixed(0) | mixed(8) | mixed(16);
            }
        });
    };
    draw(&mut l, None, 0.0);
    l.present(255);
    change();
    std::thread::sleep(Duration::from_millis(110)); // the page lays itself out for its new size
    let b = shoot(hwnd);
    play(300, |t| {
        draw(&mut l, b.as_ref(), t);
        l.present(255);
    });
    show();
    settle(&l, 40);
}

/// The old picture stays on top and fades, while the window changes below it.
pub fn soften(hwnd: isize) {
    let Some(a) = shoot(hwnd) else { return };
    let Some(mut l) = Layer::new(a.x, a.y, a.w, a.h) else { return };
    l.pixels().copy_from_slice(&a.px);
    l.present(255);
    std::thread::sleep(Duration::from_millis(170));
    play(240, |t| l.present(255 - (smooth(t) * 255.0) as u8));
}
