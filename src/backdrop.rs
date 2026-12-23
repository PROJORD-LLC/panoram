//! The window's background: refracted, prism-split light, the same as behind the projord.com
//! home hero, drawn on the GPU (see backdrop.wgsl). The page color stays underneath, so on the
//! light theme only pastel fringes show and on dark the beams glow softly.
//!
//! Drawn at half resolution like the website (the light is soft, and it costs a quarter of the
//! work), at most `FPS` frames a second, and not at all while the window is minimized.

use eframe::egui;
use eframe::egui_wgpu::{self, wgpu, CallbackResources, CallbackTrait, ScreenDescriptor};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

pub const FPS: f32 = 30.0;
/// Light texture pixels per screen pixel.
const RES: f32 = 0.5;

struct Gpu {
    light: wgpu::RenderPipeline,
    blit: wgpu::RenderPipeline,
    uniforms: wgpu::Buffer,
    light_group: wgpu::BindGroup,
    blit_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// The light texture, its size, and the bind group that samples it.
    target: Option<(wgpu::TextureView, [u32; 2], wgpu::BindGroup)>,
    linear_out: bool,
}

/// Sets the pipelines up once, when the window is created. Without wgpu (another renderer)
/// there's no backdrop and the page stays plain.
pub fn install(cc: &eframe::CreationContext<'_>) -> bool {
    let Some(rs) = cc.wgpu_render_state.as_ref() else { return false };
    let device = &rs.device;
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("backdrop"),
        source: wgpu::ShaderSource::Wgsl(include_str!(concat!(env!("OUT_DIR"), "/backdrop.wgsl")).into()),
    });
    let uniform_entry = wgpu::BindGroupLayoutEntry {
        binding: 0,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let light_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("backdrop light"),
        entries: &[uniform_entry],
    });
    let blit_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("backdrop blit"),
        entries: &[
            uniform_entry,
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    });
    let pipeline = |layout: &wgpu::BindGroupLayout, entry: &str, format: wgpu::TextureFormat| {
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("backdrop"),
            bind_group_layouts: &[Some(layout)],
            immediate_size: 0,
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(entry),
            layout: Some(&pl),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    let light = pipeline(&light_layout, "fs_light", wgpu::TextureFormat::Rgba8Unorm);
    let blit = pipeline(&blit_layout, "fs_blit", rs.target_format);
    let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("backdrop uniforms"),
        size: 128,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let light_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("backdrop light"),
        layout: &light_layout,
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniforms.as_entire_binding() }],
    });
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("backdrop"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    rs.renderer.write().callback_resources.insert(Gpu {
        light,
        blit,
        uniforms,
        light_group,
        blit_layout,
        sampler,
        target: None,
        linear_out: rs.target_format.is_srgb(),
    });
    true
}

/// Seconds of light time: a random start, so the light isn't the same every time Panoram opens.
fn time() -> f32 {
    static START: OnceLock<(Instant, f32)> = OnceLock::new();
    let (t0, offset) = START.get_or_init(|| {
        // For checking the light: PANORAM_LIGHT_TIME=590 starts it at that many seconds.
        if let Some(t) = std::env::var("PANORAM_LIGHT_TIME").ok().and_then(|t| t.parse::<f32>().ok()) {
            return (Instant::now(), t);
        }
        let r = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        (Instant::now(), (r % 600_000) as f32 / 1000.0)
    });
    offset + t0.elapsed().as_secs_f32()
}

struct Paint {
    /// The area to cover, in physical pixels: top-left and size.
    origin: [f32; 2],
    full: [f32; 2],
    light: bool,
    /// The light's scale, in physical pixels: the same whatever the window's size.
    unit: f32,
    page: egui::Color32,
    /// Frosted-glass cards (frame pixels) and their tint and corner radius.
    glass: Vec<[f32; 4]>,
    tint: egui::Color32,
    radius: f32,
    blur: f32,
}

impl CallbackTrait for Paint {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen: &ScreenDescriptor,
        encoder: &mut wgpu::CommandEncoder,
        res: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let Some(gpu) = res.get_mut::<Gpu>() else { return vec![] };
        let size = [
            ((self.full[0] * RES).ceil() as u32).max(1),
            ((self.full[1] * RES).ceil() as u32).max(1),
        ];
        if gpu.target.as_ref().is_none_or(|t| t.1 != size) {
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("backdrop light"),
                size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = tex.create_view(&Default::default());
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("backdrop blit"),
                layout: &gpu.blit_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: gpu.uniforms.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&view) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&gpu.sampler) },
                ],
            });
            gpu.target = Some((view, size, group));
        }
        let page = self.page.to_normalized_gamma_f32();
        let tint = self.tint.to_normalized_gamma_f32();
        let g = |i: usize| self.glass.get(i).copied().unwrap_or([0.0; 4]);
        let (g0, g1) = (g(0), g(1));
        let u: [f32; 32] = [
            size[0] as f32,
            size[1] as f32,
            self.full[0],
            self.full[1],
            self.origin[0],
            self.origin[1],
            time(),
            if self.light { 1.0 } else { 0.0 },
            if gpu.linear_out { 1.0 } else { 0.0 },
            self.unit * RES,
            0.0,
            0.0,
            page[0],
            page[1],
            page[2],
            1.0,
            g0[0], g0[1], g0[2], g0[3],
            g1[0], g1[1], g1[2], g1[3],
            tint[0], tint[1], tint[2], tint[3],
            self.radius,
            self.glass.len().min(2) as f32,
            self.blur,
            0.0,
        ];
        let bytes: Vec<u8> = u.iter().flat_map(|f| f.to_le_bytes()).collect();
        queue.write_buffer(&gpu.uniforms, 0, &bytes);
        let Some((view, _, _)) = &gpu.target else { return vec![] };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("backdrop light"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&gpu.light);
        pass.set_bind_group(0, &gpu.light_group, &[]);
        pass.draw(0..3, 0..1);
        vec![]
    }

    fn paint(&self, _info: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, res: &CallbackResources) {
        let Some(gpu) = res.get::<Gpu>() else { return };
        let Some((_, _, group)) = &gpu.target else { return };
        pass.set_pipeline(&gpu.blit);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// Corner radius of the glass cards, in points (the cards' frames use the same).
pub const CARD_RADIUS: u8 = 22;

/// The glass cards' tint: the card color, letting some of the light through. On light, nearly
/// white, so dark text stays easy to read whatever is behind the window.
pub fn tint(card: egui::Color32, dark: bool) -> egui::Color32 {
    let a = if dark { 0.6 } else { 0.86 };
    egui::Color32::from_rgba_unmultiplied(card.r(), card.g(), card.b(), (a * 255.0) as u8)
}

/// The thin edge that catches the light on a glass card.
pub fn glass_edge(dark: bool) -> egui::Stroke {
    let c = if dark {
        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 18)
    } else {
        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 150)
    };
    egui::Stroke::new(1.0, c)
}

/// Paints the backdrop over `rect` (normally the whole window), under everything drawn after it,
/// and asks for the next frame. `glass` are the cards (in points) that show the light frosted.
pub fn paint(ui: &egui::Ui, rect: egui::Rect, glass: &[egui::Rect], card: egui::Color32) {
    let ppp = ui.ctx().pixels_per_point();
    let dark = ui.visuals().dark_mode;
    let cb = Paint {
        origin: [rect.min.x * ppp, rect.min.y * ppp],
        full: [rect.width() * ppp, rect.height() * ppp],
        light: !dark,
        // About the height of Panoram's window, as the light was tuned for.
        unit: 520.0 * ppp,
        page: ui.visuals().panel_fill,
        glass: glass.iter().take(2).map(|r| [r.min.x * ppp, r.min.y * ppp, r.max.x * ppp, r.max.y * ppp]).collect(),
        tint: tint(card, dark),
        radius: CARD_RADIUS as f32 * ppp,
        blur: 40.0 * ppp,
    };
    ui.painter().add(egui_wgpu::Callback::new_paint_callback(rect, cb));
    let minimized = ui.ctx().input(|i| i.viewport().minimized.unwrap_or(false));
    if !minimized {
        ui.ctx().request_repaint_after(Duration::from_secs_f32(1.0 / FPS));
    }
}
