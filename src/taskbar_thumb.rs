//! The picture over Panoram's taskbar button (Windows): the bubble as it is now, or Panoram's mark
//! while the bubble is hidden. The window behind the button is off screen, so Windows' own
//! picture of it would be a black box; Panoram hands Windows this picture instead (DWM's "iconic"
//! thumbnails), and turns off the full-screen peek, which would show that same empty window.

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

/// The window behind the button (0: none).
static HWND: AtomicIsize = AtomicIsize::new(0);
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The bubble as last drawn: width, height and premultiplied BGRA pixels.
static LAST: Mutex<Option<(usize, usize, Vec<u8>)>> = Mutex::new(None);
static ASKED_AT: Mutex<Option<Instant>> = Mutex::new(None);

/// Whether the bar should hand over its pictures (only while the button shows).
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// The bar was drawn (None: it's hidden). Windows is asked for a new picture at most 4 times a
/// second.
pub fn bar_drawn(frame: Option<(&[u8], usize, usize)>) {
    if let Ok(mut l) = LAST.lock() {
        *l = frame.map(|(px, w, h)| (w, h, px.to_vec()));
    }
    let due = ASKED_AT.lock().ok().is_some_and(|mut a| {
        let due = a.is_none_or(|t| t.elapsed().as_millis() >= 250);
        if due {
            *a = Some(Instant::now());
        }
        due
    });
    if due {
        refresh();
    }
}

fn refresh() {
    #[cfg(windows)]
    {
        let h = HWND.load(Ordering::Relaxed);
        if h != 0 {
            unsafe { windows_sys::Win32::Graphics::Dwm::DwmInvalidateIconicBitmaps(h as _) };
        }
    }
}

/// The button went away: stop handing over pictures.
pub fn stop() {
    ACTIVE.store(false, Ordering::Relaxed);
    if let Ok(mut l) = LAST.lock() {
        *l = None;
    }
}

/// Fits `w`×`h` into `max_w`×`max_h`, keeping its shape, at most twice its size.
fn fit(w: usize, h: usize, max_w: usize, max_h: usize) -> (usize, usize) {
    let k = (max_w as f32 / w.max(1) as f32).min(max_h as f32 / h.max(1) as f32).min(2.0);
    (((w as f32 * k).round() as usize).clamp(1, max_w.max(1)), ((h as f32 * k).round() as usize).clamp(1, max_h.max(1)))
}

/// The picture to show, premultiplied BGRA, fitting `max_w`×`max_h`.
fn picture(max_w: usize, max_h: usize) -> Option<(usize, usize, Vec<u8>)> {
    let (w, h, px) = match LAST.lock().ok().and_then(|l| l.clone()) {
        Some(f) => f,
        None => {
            // Panoram's mark: straight RGBA, so premultiply and swap to BGRA.
            let img = image::load_from_memory(crate::LOGO_PNG).ok()?.to_rgba8();
            let (w, h) = (img.width() as usize, img.height() as usize);
            let mut px = img.into_raw();
            for p in px.chunks_exact_mut(4) {
                let a = p[3] as u32;
                let (r, g, b) = (p[0] as u32 * a / 255, p[1] as u32 * a / 255, p[2] as u32 * a / 255);
                p[0] = b as u8;
                p[1] = g as u8;
                p[2] = r as u8;
            }
            (w, h, px)
        }
    };
    let (tw, th) = fit(w, h, max_w, max_h);
    let src = image::RgbaImage::from_raw(w as u32, h as u32, px)?;
    // Premultiplied pixels resize correctly channel by channel.
    let out = image::imageops::resize(&src, tw as u32, th as u32, image::imageops::FilterType::Triangle);
    Some((tw, th, out.into_raw()))
}

/// Hands Windows the button's picture for this window from now on.
#[cfg(windows)]
pub fn install(hwnd: isize) {
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_DISALLOW_PEEK, DWMWA_FORCE_ICONIC_REPRESENTATION, DWMWA_HAS_ICONIC_BITMAP,
    };
    use windows_sys::Win32::UI::Shell::SetWindowSubclass;
    if HWND.swap(hwnd, Ordering::Relaxed) == hwnd {
        return;
    }
    ACTIVE.store(true, Ordering::Relaxed);
    let on: i32 = 1;
    unsafe {
        for attr in [DWMWA_FORCE_ICONIC_REPRESENTATION, DWMWA_HAS_ICONIC_BITMAP, DWMWA_DISALLOW_PEEK] {
            DwmSetWindowAttribute(hwnd as _, attr as u32, &on as *const i32 as *const core::ffi::c_void, 4);
        }
        SetWindowSubclass(hwnd as _, Some(proc), 0x7061_6e6f, 0);
    }
}

#[cfg(windows)]
unsafe extern "system" fn proc(
    hwnd: windows_sys::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows_sys::Win32::Foundation::WPARAM,
    lparam: windows_sys::Win32::Foundation::LPARAM,
    _id: usize,
    _data: usize,
) -> windows_sys::Win32::Foundation::LRESULT {
    use windows_sys::Win32::UI::Shell::DefSubclassProc;
    use windows_sys::Win32::UI::WindowsAndMessaging::WM_DWMSENDICONICTHUMBNAIL;
    if msg == WM_DWMSENDICONICTHUMBNAIL && active() {
        let (max_w, max_h) = (((lparam >> 16) & 0xffff) as usize, (lparam & 0xffff) as usize);
        if let Some((w, h, px)) = picture(max_w, max_h) {
            unsafe { send(hwnd, w, h, &px) };
            static LOGGED: std::sync::Once = std::sync::Once::new();
            LOGGED.call_once(|| crate::logs::append("taskbar", &format!("gave Windows the button's picture: {w}x{h} (room for {max_w}x{max_h})")));
        }
        return 0;
    }
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

/// Makes a bitmap of the pixels and gives it to Windows as the button's picture.
#[cfg(windows)]
unsafe fn send(hwnd: windows_sys::Win32::Foundation::HWND, w: usize, h: usize, px: &[u8]) {
    use windows_sys::Win32::Graphics::Dwm::DwmSetIconicThumbnail;
    use windows_sys::Win32::Graphics::Gdi::{CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS};
    let mut bmi: BITMAPINFO = unsafe { std::mem::zeroed() };
    bmi.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w as i32,
        biHeight: -(h as i32),
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        ..unsafe { std::mem::zeroed() }
    };
    let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
    let bmp = unsafe { CreateDIBSection(std::ptr::null_mut(), &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0) };
    if bmp.is_null() || bits.is_null() {
        return;
    }
    let n = (w * h * 4).min(px.len());
    unsafe {
        std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u8, n);
        DwmSetIconicThumbnail(hwnd, bmp, 0);
        DeleteObject(bmp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_the_space_keeping_its_shape() {
        assert_eq!(fit(400, 100, 200, 120), (200, 50));
        assert_eq!(fit(56, 56, 200, 120), (112, 112), "small: at most twice");
        assert_eq!(fit(100, 400, 200, 120), (30, 120));
    }

    #[test]
    fn shows_the_mark_while_the_bubble_is_hidden() {
        let (w, h, px) = picture(200, 120).expect("the mark");
        assert!(w <= 200 && h <= 120);
        assert_eq!(px.len(), w * h * 4);
    }
}
