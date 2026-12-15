//! While Panoram is running, its logo sits in the top-right corner of the screen at 50% opacity so
//! you can tell at a glance that it's listening.
//!
//! The overlay is a click-through, always-on-top layered window marked `WDA_EXCLUDEFROMCAPTURE`:
//! Windows draws it for you but leaves it out of every screen capture. So the AI never sees it in
//! screenshots, and the screen-change detector never reacts to it.

#[cfg(windows)]
pub use imp::Overlay;

#[cfg(not(windows))]
pub struct Overlay;
#[cfg(not(windows))]
impl Overlay {
    pub fn show(_png: &'static [u8]) -> Overlay {
        Overlay
    }
    pub fn hide(&self) {}
}

#[cfg(windows)]
mod imp {
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::sync::Arc;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
        AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, GetSystemMetrics,
        PostMessageW, PostQuitMessage, RegisterClassExW, SetWindowDisplayAffinity, ShowWindow,
        UpdateLayeredWindow, HTTRANSPARENT, MSG, SM_CXSCREEN, SW_SHOWNOACTIVATE, ULW_ALPHA,
        WDA_EXCLUDEFROMCAPTURE, WM_CLOSE, WM_DESTROY, WM_NCHITTEST, WNDCLASSEXW, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    /// Size of the overlay square in physical pixels, and its distance from the screen edges.
    const SIZE_PX: u32 = 84;
    const MARGIN_PX: i32 = 14;
    /// 50% opacity.
    const OPACITY: u8 = 128;

    #[derive(Default)]
    struct Shared {
        hwnd: AtomicIsize,
        closed: AtomicBool,
    }

    pub struct Overlay {
        shared: Arc<Shared>,
    }

    impl Overlay {
        /// Show the overlay using the given PNG (a square, transparent logo). Returns immediately;
        /// the window lives on its own thread until [`Overlay::hide`] is called.
        pub fn show(png: &'static [u8]) -> Overlay {
            let shared = Arc::new(Shared::default());
            let s = shared.clone();
            let _ = std::thread::Builder::new()
                .name("overlay".into())
                .spawn(move || unsafe { run(png, &s) });
            Overlay { shared }
        }

        pub fn hide(&self) {
            self.shared.closed.store(true, Ordering::SeqCst);
            let h = self.shared.hwnd.swap(0, Ordering::SeqCst);
            if h != 0 {
                unsafe {
                    PostMessageW(h as HWND, WM_CLOSE, 0, 0);
                }
            }
        }
    }

    impl Drop for Overlay {
        fn drop(&mut self) {
            self.hide();
        }
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            // Never take a click: let it fall through to whatever is underneath.
            WM_NCHITTEST => HTTRANSPARENT as LRESULT,
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe fn run(png: &'static [u8], shared: &Shared) {
        let Ok(img) = image::load_from_memory(png) else { return };
        let img = image::imageops::resize(
            &img.to_rgba8(),
            SIZE_PX,
            SIZE_PX,
            image::imageops::FilterType::Lanczos3,
        );

        let hinst = GetModuleHandleW(std::ptr::null());
        let class = wide("PanoramOverlay");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassExW(&wc); // fails harmlessly if already registered by an earlier start

        let x = GetSystemMetrics(SM_CXSCREEN) - SIZE_PX as i32 - MARGIN_PX;
        let y = MARGIN_PX;
        let title = wide("Panoram");
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            x,
            y,
            SIZE_PX as i32,
            SIZE_PX as i32,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return;
        }
        // Visible to the user, invisible to screen capture (Windows 10 2004 and later).
        SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);

        // 32-bit top-down DIB with premultiplied BGRA, as UpdateLayeredWindow expects.
        let screen_dc = GetDC(std::ptr::null_mut());
        let mem_dc = CreateCompatibleDC(screen_dc);
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE_PX as i32,
            biHeight: -(SIZE_PX as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..std::mem::zeroed()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if !dib.is_null() && !bits.is_null() {
            let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (SIZE_PX * SIZE_PX * 4) as usize);
            for (i, p) in img.pixels().enumerate() {
                let a = p[3] as u32;
                dst[i * 4] = (p[2] as u32 * a / 255) as u8;
                dst[i * 4 + 1] = (p[1] as u32 * a / 255) as u8;
                dst[i * 4 + 2] = (p[0] as u32 * a / 255) as u8;
                dst[i * 4 + 3] = a as u8;
            }
            let old = SelectObject(mem_dc, dib);
            let pos = POINT { x, y };
            let size = SIZE {
                cx: SIZE_PX as i32,
                cy: SIZE_PX as i32,
            };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: OPACITY,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            UpdateLayeredWindow(hwnd, screen_dc, &pos, &size, mem_dc, &src, 0, &blend, ULW_ALPHA);
            SelectObject(mem_dc, old);
            DeleteObject(dib);
        }
        DeleteDC(mem_dc);
        ReleaseDC(std::ptr::null_mut(), screen_dc);

        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        shared.hwnd.store(hwnd as isize, Ordering::SeqCst);
        // hide() may have run while the window was being created.
        if shared.closed.load(Ordering::SeqCst) {
            DestroyWindow(hwnd);
        }

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            DispatchMessageW(&msg);
        }
    }
}
