//! A DirectX 11 window for checking the in-game overlay (cargo run -p overlay-hook --example
//! testwindow -- <seconds>): it fills every frame with magenta for that many seconds, then reads
//! back what it presented and prints the color under the bubble (top center) and in a corner.
//! With Panoram's overlay loaded into it, the top center isn't magenta.

#[cfg(windows)]
fn main() -> windows::core::Result<()> {
    use windows::core::{w, Interface};
    use windows::Win32::Foundation::*;
    use windows::Win32::Graphics::Direct3D::*;
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::Win32::Graphics::Dxgi::*;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::*;

    unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        DefWindowProcW(h, m, wp, lp)
    }
    let secs: f64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(8.0);
    unsafe {
        let inst = GetModuleHandleW(None)?;
        let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst.into(), lpszClassName: w!("PanoramD3DTest"), ..Default::default() };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0), w!("PanoramD3DTest"), w!("PanoramD3DTest"), WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            100, 100, 656, 399, None, None, Some(inst.into()), None,
        )?;
        let mut rc = RECT::default();
        GetClientRect(hwnd, &mut rc)?;
        let (cw, ch) = ((rc.right - rc.left) as u32, (rc.bottom - rc.top) as u32);
        let desc = DXGI_SWAP_CHAIN_DESC {
            BufferDesc: DXGI_MODE_DESC { Width: cw, Height: ch, Format: DXGI_FORMAT_R8G8B8A8_UNORM, ..Default::default() },
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 1,
            OutputWindow: hwnd,
            Windowed: TRUE,
            SwapEffect: DXGI_SWAP_EFFECT_SEQUENTIAL, // keeps the presented picture, to read back
            ..Default::default()
        };
        let (mut swap, mut dev, mut ctx) = (None, None, None);
        D3D11CreateDeviceAndSwapChain(None, D3D_DRIVER_TYPE_HARDWARE, Default::default(), D3D11_CREATE_DEVICE_FLAG(0), None, D3D11_SDK_VERSION,
            Some(&desc), Some(&mut swap), Some(&mut dev), None, Some(&mut ctx))?;
        let (swap, dev, ctx): (IDXGISwapChain, ID3D11Device, ID3D11DeviceContext) = (swap.unwrap(), dev.unwrap(), ctx.unwrap());
        let back: ID3D11Texture2D = swap.GetBuffer(0)?;
        let mut rtv = None;
        dev.CreateRenderTargetView(&back, None, Some(&mut rtv))?;
        let started = std::time::Instant::now();
        let mut frames = 0u32;
        while started.elapsed().as_secs_f64() < secs {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            ctx.OMSetRenderTargets(Some(&[rtv.clone()]), None);
            ctx.ClearRenderTargetView(rtv.as_ref().unwrap(), &[1.0, 0.0, 1.0, 1.0]);
            let _ = swap.Present(1, DXGI_PRESENT(0));
            frames += 1;
        }
        // Read back the last presented picture.
        let mut td = D3D11_TEXTURE2D_DESC::default();
        back.GetDesc(&mut td);
        td.Usage = D3D11_USAGE_STAGING;
        td.BindFlags = 0;
        td.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        td.MiscFlags = 0;
        let mut staging = None;
        dev.CreateTexture2D(&td, None, Some(&mut staging))?;
        let staging = staging.unwrap();
        ctx.CopyResource(&staging, &back);
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
        let px = |x: u32, y: u32| {
            let p = (m.pData as *const u8).add(y as usize * m.RowPitch as usize + x as usize * 4);
            [*p, *p.add(1), *p.add(2), *p.add(3)]
        };
        println!("frames {frames} size {cw}x{ch}");
        println!("top-center {:?}", px(cw / 2, 12));
        println!("corner {:?}", px(5, ch - 5));
        ctx.Unmap(&staging, 0);
        let _ = swap.cast::<IDXGISwapChain>();
        let _ = DestroyWindow(hwnd);
    }
    Ok(())
}

#[cfg(not(windows))]
fn main() {}
