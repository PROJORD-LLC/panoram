//! Panoram's bubble, drawn inside a full-screen game. Panoram loads this library into a game that
//! has the screen to itself (exclusive full screen), where no window can show on top. It hooks the
//! game's DirectX swap chain (`Present` and `Present1`) and, just before each frame is shown, draws
//! the bubble's picture that Panoram shares (see shared.rs) over it, the way Discord and Steam draw
//! their overlays.
//!
//! It never touches anything else in the game: it saves the game's drawing state and puts it back
//! after drawing, and any error just skips the bubble for that frame. Only DirectX 11 games are
//! drawn into for now; for others the hook passes every frame through untouched.

#[cfg(windows)]
mod shared;

#[cfg(windows)]
mod imp {
    use crate::shared::{Header, MAGIC, NAME, SIZE, STALE_MS};
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
    use windows::core::{s, w, Interface, BOOL, HRESULT, PCSTR, PCWSTR};
    use windows::Win32::Foundation::{HINSTANCE, TRUE};
    use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
    use windows::Win32::Graphics::Direct3D::*;
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::Win32::Graphics::Dxgi::*;
    use windows::Win32::System::Memory::*;
    use windows::Win32::System::SystemInformation::GetTickCount64;
    use windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
    use windows::Win32::System::Threading::{CreateThread, THREAD_CREATION_FLAGS};
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_OVERLAPPED};

    type PresentFn = unsafe extern "system" fn(*mut c_void, u32, u32) -> HRESULT;
    type Present1Fn = unsafe extern "system" fn(*mut c_void, u32, u32, *const c_void) -> HRESULT;

    static PRESENT: AtomicUsize = AtomicUsize::new(0);
    static PRESENT1: AtomicUsize = AtomicUsize::new(0);
    /// Where the shared picture is mapped in this process (0: not yet).
    static SHARED: AtomicUsize = AtomicUsize::new(0);
    static NEXT_OPEN_MS: AtomicUsize = AtomicUsize::new(0);

    const PRESENT_TEST: u32 = 1; // DXGI_PRESENT_TEST: nothing is shown

    #[no_mangle]
    pub extern "system" fn DllMain(_: HINSTANCE, reason: u32, _: *mut c_void) -> BOOL {
        if reason == DLL_PROCESS_ATTACH {
            // Nothing heavy while Windows holds the loader lock: the hook goes in on its own thread.
            unsafe {
                let _ = CreateThread(None, 0, Some(install), None, THREAD_CREATION_FLAGS(0), None);
            }
        }
        TRUE
    }

    /// Finds the swap chain's `Present` and `Present1` (shared by every swap chain in the process)
    /// from a throwaway one, and points them at ours.
    unsafe extern "system" fn install(_: *mut c_void) -> u32 {
        let Ok(hwnd) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("Panoram"), WS_OVERLAPPED, 0, 0, 64, 64, None, None, None, None)
        else {
            return 1;
        };
        let desc = DXGI_SWAP_CHAIN_DESC {
            BufferDesc: DXGI_MODE_DESC { Width: 64, Height: 64, Format: DXGI_FORMAT_B8G8R8A8_UNORM, ..Default::default() },
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 1,
            OutputWindow: hwnd,
            Windowed: TRUE,
            SwapEffect: DXGI_SWAP_EFFECT_DISCARD,
            ..Default::default()
        };
        let mut swap: Option<IDXGISwapChain> = None;
        let made = D3D11CreateDeviceAndSwapChain(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            Default::default(),
            D3D11_CREATE_DEVICE_FLAG(0),
            None,
            D3D11_SDK_VERSION,
            Some(&desc),
            Some(&mut swap),
            None,
            None,
            None,
        );
        if made.is_ok() {
            if let Some(swap) = &swap {
                let vtable = *(swap.as_raw() as *const *mut usize);
                patch(vtable.add(8), hooked_present as *const () as usize, &PRESENT);
                if let Ok(s1) = swap.cast::<IDXGISwapChain1>() {
                    let vtable1 = *(s1.as_raw() as *const *mut usize);
                    patch(vtable1.add(22), hooked_present1 as *const () as usize, &PRESENT1);
                }
            }
        }
        drop(swap);
        let _ = DestroyWindow(hwnd);
        0
    }

    unsafe fn patch(slot: *mut usize, ours: usize, keep: &AtomicUsize) {
        if *slot == ours {
            return; // already in (loaded twice)
        }
        let mut old = PAGE_PROTECTION_FLAGS(0);
        if VirtualProtect(slot as *const c_void, std::mem::size_of::<usize>(), PAGE_READWRITE, &mut old).is_ok() {
            keep.store(*slot, Ordering::SeqCst);
            *slot = ours;
            let _ = VirtualProtect(slot as *const c_void, std::mem::size_of::<usize>(), old, &mut old);
        }
    }

    unsafe extern "system" fn hooked_present(this: *mut c_void, sync: u32, flags: u32) -> HRESULT {
        if flags & PRESENT_TEST == 0 {
            overlay(this);
        }
        let original: PresentFn = std::mem::transmute(PRESENT.load(Ordering::SeqCst));
        original(this, sync, flags)
    }

    unsafe extern "system" fn hooked_present1(this: *mut c_void, sync: u32, flags: u32, params: *const c_void) -> HRESULT {
        if flags & PRESENT_TEST == 0 {
            overlay(this);
        }
        let original: Present1Fn = std::mem::transmute(PRESENT1.load(Ordering::SeqCst));
        original(this, sync, flags, params)
    }

    /// The shared picture's header, if Panoram is running and has written lately.
    unsafe fn shared() -> Option<*mut Header> {
        let mut base = SHARED.load(Ordering::Relaxed);
        if base == 0 {
            let now = GetTickCount64() as usize;
            if now < NEXT_OPEN_MS.load(Ordering::Relaxed) {
                return None;
            }
            NEXT_OPEN_MS.store(now + 1000, Ordering::Relaxed);
            let name: Vec<u16> = NAME.encode_utf16().chain(Some(0)).collect();
            let map = OpenFileMappingW(FILE_MAP_READ.0, false, PCWSTR(name.as_ptr())).ok()?;
            let view = MapViewOfFile(map, FILE_MAP_READ, 0, 0, SIZE);
            if view.Value.is_null() {
                return None;
            }
            base = view.Value as usize;
            SHARED.store(base, Ordering::Relaxed);
        }
        let h = base as *mut Header;
        let fresh = GetTickCount64().saturating_sub(std::ptr::read_volatile(&(*h).alive_ms)) < STALE_MS;
        ((*h).magic == MAGIC && fresh).then_some(h)
    }

    /// Draws the bubble over the frame about to be shown. Never fails the game's frame.
    unsafe fn overlay(this: *mut c_void) {
        let _ = std::panic::catch_unwind(|| {
            let Some(h) = shared() else { return };
            if (*h).visible == 0 || (*h).hide != 0 {
                return;
            }
            let Some(swap) = IDXGISwapChain::from_raw_borrowed(&this) else { return };
            let Ok(device) = swap.GetDevice::<ID3D11Device>() else { return }; // DirectX 12 and others: not yet
            RENDERER.with(|r| {
                let mut r = r.borrow_mut();
                if r.as_ref().is_none_or(|r| r.device != device.as_raw() as usize) {
                    *r = Renderer::new(&device).ok();
                }
                if let Some(r) = r.as_mut() {
                    let _ = r.draw(&device, swap, h);
                }
            });
        });
    }

    thread_local! {
        static RENDERER: RefCell<Option<Renderer>> = const { RefCell::new(None) };
    }

    const SHADER: &str = r"
cbuffer Place : register(b0) { float4 rect; };
struct V { float4 pos : SV_Position; float2 uv : TEXCOORD0; };
V vs(uint id : SV_VertexID) {
    float2 t = float2(id & 1, id >> 1);
    V v;
    v.pos = float4(lerp(rect.x, rect.z, t.x), lerp(rect.y, rect.w, t.y), 0, 1);
    v.uv = t;
    return v;
}
Texture2D picture : register(t0);
SamplerState linear_clamp : register(s0);
float4 ps(V v) : SV_Target { return picture.Sample(linear_clamp, v.uv); }
";

    unsafe fn compile(entry: PCSTR, target: PCSTR) -> windows::core::Result<Vec<u8>> {
        let mut code = None;
        D3DCompile(SHADER.as_ptr() as *const c_void, SHADER.len(), PCSTR::null(), None, None, entry, target, 0, 0, &mut code, None)?;
        let code: ID3DBlob = code.ok_or_else(windows::core::Error::empty)?;
        Ok(std::slice::from_raw_parts(code.GetBufferPointer() as *const u8, code.GetBufferSize()).to_vec())
    }

    struct Renderer {
        device: usize,
        vs: ID3D11VertexShader,
        ps: ID3D11PixelShader,
        place: ID3D11Buffer,
        blend: ID3D11BlendState,
        raster: ID3D11RasterizerState,
        depth: ID3D11DepthStencilState,
        sampler: ID3D11SamplerState,
        picture: Option<(ID3D11Texture2D, ID3D11ShaderResourceView, u32, u32)>,
        seq: u32,
    }

    impl Renderer {
        unsafe fn new(device: &ID3D11Device) -> windows::core::Result<Renderer> {
            let (mut vs, mut ps, mut place, mut blend, mut raster, mut depth, mut sampler) = (None, None, None, None, None, None, None);
            device.CreateVertexShader(&compile(s!("vs"), s!("vs_4_0"))?, None, Some(&mut vs))?;
            device.CreatePixelShader(&compile(s!("ps"), s!("ps_4_0"))?, None, Some(&mut ps))?;
            let cb = D3D11_BUFFER_DESC {
                ByteWidth: 16,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            };
            device.CreateBuffer(&cb, None, Some(&mut place))?;
            let mut bd = D3D11_BLEND_DESC::default();
            bd.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: TRUE,
                SrcBlend: D3D11_BLEND_ONE, // the picture is premultiplied
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            device.CreateBlendState(&bd, Some(&mut blend))?;
            let rd = D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, DepthClipEnable: TRUE, ..Default::default() };
            device.CreateRasterizerState(&rd, Some(&mut raster))?;
            let dd = D3D11_DEPTH_STENCIL_DESC::default(); // no depth test, no stencil
            device.CreateDepthStencilState(&dd, Some(&mut depth))?;
            let sd = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MaxLOD: f32::MAX,
                ..Default::default()
            };
            device.CreateSamplerState(&sd, Some(&mut sampler))?;
            let none = windows::core::Error::empty;
            Ok(Renderer {
                device: device.as_raw() as usize,
                vs: vs.ok_or_else(none)?,
                ps: ps.ok_or_else(none)?,
                place: place.ok_or_else(none)?,
                blend: blend.ok_or_else(none)?,
                raster: raster.ok_or_else(none)?,
                depth: depth.ok_or_else(none)?,
                sampler: sampler.ok_or_else(none)?,
                picture: None,
                seq: u32::MAX,
            })
        }

        /// Copies Panoram's latest picture into the texture, if it changed and isn't mid-write.
        unsafe fn refresh(&mut self, device: &ID3D11Device, ctx: &ID3D11DeviceContext, h: *mut Header) -> windows::core::Result<()> {
            let seq = &*(std::ptr::addr_of!((*h).seq) as *const AtomicU32);
            let before = seq.load(Ordering::Acquire);
            if before & 1 == 1 || before == self.seq && self.picture.is_some() {
                return Ok(());
            }
            let (w, hgt) = ((*h).width, (*h).height);
            if w == 0 || hgt == 0 || (w as usize * hgt as usize * 4) > crate::shared::MAX_PIXELS {
                return Ok(());
            }
            if self.picture.as_ref().is_none_or(|p| p.2 != w || p.3 != hgt) {
                let td = D3D11_TEXTURE2D_DESC {
                    Width: w,
                    Height: hgt,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DYNAMIC,
                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                    CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                    MiscFlags: 0,
                };
                let (mut tex, mut view) = (None, None);
                device.CreateTexture2D(&td, None, Some(&mut tex))?;
                let tex: ID3D11Texture2D = tex.ok_or_else(windows::core::Error::empty)?;
                device.CreateShaderResourceView(&tex, None, Some(&mut view))?;
                self.picture = Some((tex, view.ok_or_else(windows::core::Error::empty)?, w, hgt));
            }
            let (tex, ..) = self.picture.as_ref().unwrap();
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(tex, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut m))?;
            let src = (h as *const u8).add(std::mem::size_of::<Header>());
            let row = w as usize * 4;
            for y in 0..hgt as usize {
                std::ptr::copy_nonoverlapping(src.add(y * row), (m.pData as *mut u8).add(y * m.RowPitch as usize), row);
            }
            ctx.Unmap(tex, 0);
            // Changed while copying: take it again next frame.
            if seq.load(Ordering::Acquire) == before {
                self.seq = before;
            }
            Ok(())
        }

        unsafe fn draw(&mut self, device: &ID3D11Device, swap: &IDXGISwapChain, h: *mut Header) -> windows::core::Result<()> {
            let ctx = device.GetImmediateContext()?;
            self.refresh(device, &ctx, h)?;
            let Some((_, view, ..)) = self.picture.clone() else { return Ok(()) };
            let back: ID3D11Texture2D = swap.GetBuffer(0)?;
            let mut bd = D3D11_TEXTURE2D_DESC::default();
            back.GetDesc(&mut bd);
            let mut rtv = None;
            device.CreateRenderTargetView(&back, None, Some(&mut rtv))?;
            let (bw, bh) = (bd.Width as f32, bd.Height as f32);
            // Panoram's window in screen pixels, scaled to the game's picture.
            let (sw, sh) = ((*h).screen_w.max(1) as f32, (*h).screen_h.max(1) as f32);
            let x0 = (*h).left as f32 / sw;
            let y0 = (*h).top as f32 / sh;
            let x1 = x0 + (*h).width as f32 / sw;
            let y1 = y0 + (*h).height as f32 / sh;
            let rect = [x0 * 2.0 - 1.0, 1.0 - y0 * 2.0, x1 * 2.0 - 1.0, 1.0 - y1 * 2.0];
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(&self.place, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut m))?;
            std::ptr::copy_nonoverlapping(rect.as_ptr(), m.pData as *mut f32, 4);
            ctx.Unmap(&self.place, 0);

            let saved = Saved::take(&ctx);
            ctx.OMSetRenderTargets(Some(&[rtv]), None);
            ctx.OMSetBlendState(&self.blend, None, 0xffff_ffff);
            ctx.OMSetDepthStencilState(&self.depth, 0);
            ctx.RSSetState(&self.raster);
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: bw, Height: bh, MinDepth: 0.0, MaxDepth: 1.0 }]));
            ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            ctx.IASetInputLayout(None);
            ctx.VSSetShader(&self.vs, None);
            ctx.VSSetConstantBuffers(0, Some(&[Some(self.place.clone())]));
            ctx.GSSetShader(None, None);
            ctx.HSSetShader(None, None);
            ctx.DSSetShader(None, None);
            ctx.PSSetShader(&self.ps, None);
            ctx.PSSetShaderResources(0, Some(&[Some(view)]));
            ctx.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            ctx.Draw(4, 0);
            saved.restore(&ctx);
            Ok(())
        }
    }

    /// The game's drawing state that the bubble changes, to put back exactly.
    struct Saved {
        rtvs: [Option<ID3D11RenderTargetView>; 8],
        dsv: Option<ID3D11DepthStencilView>,
        blend: Option<ID3D11BlendState>,
        blend_factor: [f32; 4],
        sample_mask: u32,
        depth: Option<ID3D11DepthStencilState>,
        stencil_ref: u32,
        raster: Option<ID3D11RasterizerState>,
        viewports: Vec<D3D11_VIEWPORT>,
        topology: D3D_PRIMITIVE_TOPOLOGY,
        layout: Option<ID3D11InputLayout>,
        vs: Option<ID3D11VertexShader>,
        vs_cb: [Option<ID3D11Buffer>; 1],
        gs: Option<ID3D11GeometryShader>,
        hs: Option<ID3D11HullShader>,
        ds: Option<ID3D11DomainShader>,
        ps: Option<ID3D11PixelShader>,
        ps_srv: [Option<ID3D11ShaderResourceView>; 1],
        ps_sampler: [Option<ID3D11SamplerState>; 1],
    }

    impl Saved {
        unsafe fn take(ctx: &ID3D11DeviceContext) -> Saved {
            let mut s = Saved {
                rtvs: Default::default(),
                dsv: None,
                blend: None,
                blend_factor: [0.0; 4],
                sample_mask: 0,
                depth: None,
                stencil_ref: 0,
                raster: ctx.RSGetState().ok(),
                viewports: vec![D3D11_VIEWPORT::default(); 16],
                topology: ctx.IAGetPrimitiveTopology(),
                layout: ctx.IAGetInputLayout().ok(),
                vs: None,
                vs_cb: Default::default(),
                gs: None,
                hs: None,
                ds: None,
                ps: None,
                ps_srv: Default::default(),
                ps_sampler: Default::default(),
            };
            ctx.OMGetRenderTargets(Some(&mut s.rtvs), Some(&mut s.dsv));
            ctx.OMGetBlendState(Some(&mut s.blend), Some(&mut s.blend_factor), Some(&mut s.sample_mask));
            ctx.OMGetDepthStencilState(Some(&mut s.depth), Some(&mut s.stencil_ref));
            let mut n = 16u32;
            ctx.RSGetViewports(&mut n, Some(s.viewports.as_mut_ptr()));
            s.viewports.truncate(n as usize);
            ctx.VSGetShader(&mut s.vs, None, None);
            ctx.VSGetConstantBuffers(0, Some(&mut s.vs_cb));
            ctx.GSGetShader(&mut s.gs, None, None);
            ctx.HSGetShader(&mut s.hs, None, None);
            ctx.DSGetShader(&mut s.ds, None, None);
            ctx.PSGetShader(&mut s.ps, None, None);
            ctx.PSGetShaderResources(0, Some(&mut s.ps_srv));
            ctx.PSGetSamplers(0, Some(&mut s.ps_sampler));
            s
        }

        unsafe fn restore(self, ctx: &ID3D11DeviceContext) {
            ctx.OMSetRenderTargets(Some(&self.rtvs), self.dsv.as_ref());
            ctx.OMSetBlendState(self.blend.as_ref(), Some(&self.blend_factor), self.sample_mask);
            ctx.OMSetDepthStencilState(self.depth.as_ref(), self.stencil_ref);
            ctx.RSSetState(self.raster.as_ref());
            ctx.RSSetViewports(Some(&self.viewports));
            ctx.IASetPrimitiveTopology(self.topology);
            ctx.IASetInputLayout(self.layout.as_ref());
            ctx.VSSetShader(self.vs.as_ref(), None);
            ctx.VSSetConstantBuffers(0, Some(&self.vs_cb));
            ctx.GSSetShader(self.gs.as_ref(), None);
            ctx.HSSetShader(self.hs.as_ref(), None);
            ctx.DSSetShader(self.ds.as_ref(), None);
            ctx.PSSetShader(self.ps.as_ref(), None);
            ctx.PSSetShaderResources(0, Some(&self.ps_srv));
            ctx.PSSetSamplers(0, Some(&self.ps_sampler));
        }
    }

}
