//! The 3D scene on the GPU: terrain tiles (textured, or shaded by height), lines with a
//! width in pixels (the track, its curtain), and the vehicle (lit and outlined, then its
//! glow: prop discs, lights, exhaust and shadow, blended), with depth, fog into the sky,
//! in an offscreen target (4× multisampled) that egui's pass then copies to the screen.
//! Depth is reversed (1 near, 0 far) in 32-bit float, precise from a meter to the horizon.
//! Without terrain the scene is only the vehicle, copied over what egui drew beneath it.

use super::mesh::{self, Mesh, Vertex};
use super::tile::TileId;
use eframe::egui_wgpu::{self, wgpu, CallbackResources, CallbackTrait, ScreenDescriptor};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use wgpu::util::DeviceExt;

const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Samples per pixel in the 3D target: smooth edges on the vehicle, the lines and the terrain.
const MSAA: u32 = 4;
/// Per-tile uniforms are this far apart (the minimum alignment for dynamic offsets).
const TILE_STRIDE: u64 = 256;

/// Uniforms for every draw (matches `Globals` in the shader).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Globals {
    /// Column-major view-projection, eye at the origin.
    pub view_proj: [[f32; 4]; 4],
    pub sky: [f32; 4],
    /// Sun direction (xyz) and the scene's base altitude (w).
    pub light: [f32; 4],
    /// Fog start and end (meters), vertical exaggeration, 1 to shade by height (no imagery).
    pub fog: [f32; 4],
    /// Half the viewport's size in pixels, the vehicle's outline width in pixels, unused.
    pub viewport: [f32; 4],
}

fn bytes_of<T>(v: &[T]) -> &[u8] {
    // SAFETY: only used with repr(C) types of f32 / u32 / u8, with no padding.
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast(), std::mem::size_of_val(v)) }
}

/// One corner of a line segment widened on screen (six per segment).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct LineVertex {
    /// The segment's ends, relative to the eye.
    pub a: [f32; 3],
    pub width: f32,
    pub b: [f32; 3],
    /// Which side (−1, 1) and which end (0 at a, 1 at b).
    pub side: f32,
    pub end: f32,
    pub color: [u8; 4],
}

impl LineVertex {
    /// The six corners of a segment from `a` to `b`, `width` pixels wide.
    pub fn segment(out: &mut Vec<LineVertex>, a: [f32; 3], b: [f32; 3], width: f32, color: [u8; 4]) {
        for (side, end) in [(-1.0, 0.0), (1.0, 0.0), (-1.0, 1.0), (-1.0, 1.0), (1.0, 0.0), (1.0, 1.0)] {
            out.push(LineVertex { a, width, b, side, end, color });
        }
    }
}

/// One corner of the vehicle's triangles, relative to the eye (see `vehicle_model::Vert`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct MeshVertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub outline: [f32; 3],
    pub color: [u8; 4],
}

/// One frame's scene, handed to egui's paint callback.
pub struct Scene {
    pub generation: u64,
    pub globals: Globals,
    /// Each tile with its anchor relative to the eye.
    pub tiles: Vec<(TileId, u32, [f32; 3])>,
    pub uploads: Vec<(TileId, Arc<Mesh>, Option<Arc<image::RgbaImage>>)>,
    pub evict: Vec<TileId>,
    pub confirmed: Arc<Mutex<Vec<TileId>>>,
    pub wireframe: bool,
    pub lines: Vec<LineVertex>,
    /// The vehicle: lit and outlined, then blended over it (alpha not premultiplied).
    pub solid: Vec<MeshVertex>,
    pub glow: Vec<MeshVertex>,
    /// Clear to transparent and blend the result over what egui drew (no terrain).
    pub overlay: bool,
    pub clear: [f64; 4],
}

struct GpuTile {
    vertices: wgpu::Buffer,
    texture: wgpu::BindGroup,
}

struct Target {
    size: [u32; 2],
    /// Drawn into multisampled, resolved into `color`.
    msaa: wgpu::TextureView,
    color: wgpu::TextureView,
    depth: wgpu::TextureView,
    blit: wgpu::BindGroup,
}

/// Which view a scene is for: each has its own tiles, buffers and target, since every
/// view's `prepare` runs before any view's `paint`, and buffer writes land before the
/// frame's first draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Instance {
    View3d,
    /// The 3D view's vehicle alone, over egui's grid and track (no terrain).
    View3dOverlay,
    Hud,
}

/// One view's tiles, buffers and target.
struct Slot {
    globals: wgpu::Buffer,
    globals_bg: wgpu::BindGroup,
    tile_buf: wgpu::Buffer,
    tile_cap: u64,
    tile_bg: wgpu::BindGroup,
    /// The per-tile offsets as written to `tile_buf`, kept between frames.
    tile_bytes: Vec<u8>,
    tiles: HashMap<TileId, GpuTile>,
    generation: u64,
    line_buf: wgpu::Buffer,
    line_cap: u64,
    solid_buf: wgpu::Buffer,
    solid_cap: u64,
    glow_buf: wgpu::Buffer,
    glow_cap: u64,
    target: Option<Target>,
    /// The last scene was an overlay: blended over egui's drawing when copied.
    overlay: bool,
}

/// Pipelines and each view's cached tiles, kept in egui's callback resources.
pub struct Gpu {
    terrain: wgpu::RenderPipeline,
    wire: wgpu::RenderPipeline,
    lines: wgpu::RenderPipeline,
    mesh: wgpu::RenderPipeline,
    outline: wgpu::RenderPipeline,
    glow: wgpu::RenderPipeline,
    blit: wgpu::RenderPipeline,
    blit_over: wgpu::RenderPipeline,
    globals_layout: wgpu::BindGroupLayout,
    tile_layout: wgpu::BindGroupLayout,
    tex_layout: wgpu::BindGroupLayout,
    blit_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    blank: wgpu::BindGroup,
    indices: HashMap<u32, (wgpu::Buffer, u32, wgpu::Buffer, u32)>,
    slots: HashMap<Instance, Slot>,
    srgb_out: bool,
}

const SHADER: &str = r#"
struct Globals {
    view_proj: mat4x4<f32>,
    sky: vec4<f32>,
    light: vec4<f32>,
    fog: vec4<f32>,
    viewport: vec4<f32>,
};
@group(0) @binding(0) var<uniform> g: Globals;
struct TileU { offset: vec4<f32> };
@group(1) @binding(0) var<uniform> tile: TileU;
@group(2) @binding(0) var tex: texture_2d<f32>;
@group(2) @binding(1) var samp: sampler;

struct VIn {
    @location(0) pos: vec3<f32>,
    @location(1) h: f32,
    @location(2) uv: vec2<f32>,
    @location(3) normal: vec3<f32>,
};
struct VOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) dist: f32,
    @location(3) alt: f32,
};

@vertex
fn vs_terrain(v: VIn) -> VOut {
    var out: VOut;
    let p = v.pos + tile.offset.xyz + vec3<f32>(0.0, 0.0, (g.fog.z - 1.0) * v.h);
    out.clip = g.view_proj * vec4<f32>(p, 1.0);
    out.uv = v.uv;
    out.normal = v.normal;
    out.dist = length(p);
    out.alt = v.h + g.light.w;
    return out;
}

// Height colors for terrain without imagery: lowland green to rock to snow.
fn relief(alt: f32) -> vec3<f32> {
    let t = clamp(alt / 3000.0, 0.0, 1.0);
    let low = vec3<f32>(0.33, 0.47, 0.26);
    let mid = vec3<f32>(0.55, 0.48, 0.36);
    let high = vec3<f32>(0.92, 0.92, 0.94);
    return select(mix(mid, high, (t - 0.5) * 2.0), mix(low, mid, t * 2.0), t < 0.5);
}

fn fogged(c: vec3<f32>, dist: f32) -> vec4<f32> {
    let f = smoothstep(g.fog.x, g.fog.y, dist);
    return vec4<f32>(mix(c, g.sky.rgb, f), 1.0);
}

@fragment
fn fs_terrain(v: VOut) -> @location(0) vec4<f32> {
    let n = normalize(v.normal);
    let sun = max(dot(n, normalize(g.light.xyz)), 0.0);
    var c: vec3<f32>;
    if (g.fog.w > 0.5) {
        c = relief(v.alt) * (0.45 + 0.6 * sun);
    } else {
        // Imagery has its own shadows: lit only a little.
        c = textureSample(tex, samp, v.uv).rgb * (0.85 + 0.2 * sun);
    }
    return fogged(c, v.dist);
}

@fragment
fn fs_wire(v: VOut) -> @location(0) vec4<f32> {
    return fogged(vec3<f32>(0.45, 0.75, 0.55), v.dist);
}

struct LIn {
    @location(0) a: vec3<f32>,
    @location(1) width: f32,
    @location(2) b: vec3<f32>,
    @location(3) side: f32,
    @location(4) end: f32,
    @location(5) color: vec4<f32>,
};
struct LOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_line(v: LIn) -> LOut {
    var out: LOut;
    let ca = g.view_proj * vec4<f32>(v.a, 1.0);
    let cb = g.view_proj * vec4<f32>(v.b, 1.0);
    let px = g.viewport.xy;
    let sa = ca.xy / ca.w * px;
    let sb = cb.xy / cb.w * px;
    var d = sb - sa;
    if (length(d) < 1e-6) { d = vec2<f32>(1.0, 0.0); }
    let nrm = normalize(vec2<f32>(-d.y, d.x));
    var c = select(ca, cb, v.end > 0.5);
    c = vec4<f32>(c.xy + nrm * v.side * v.width / px * c.w, c.z * 1.0005, c.w);
    out.clip = c;
    out.color = v.color;
    return out;
}

@fragment
fn fs_line(v: LOut) -> @location(0) vec4<f32> {
    return v.color;
}

// The vehicle. A normal of zero is unlit (lights, glow); the solid's alpha is its gloss.
struct MIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) outline: vec3<f32>,
    @location(3) color: vec4<f32>,
};
struct MOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) color: vec4<f32>,
    @location(2) pos: vec3<f32>,
};

@vertex
fn vs_mesh(v: MIn) -> MOut {
    var out: MOut;
    out.clip = g.view_proj * vec4<f32>(v.pos, 1.0);
    out.normal = v.normal;
    out.color = v.color;
    out.pos = v.pos;
    return out;
}

// As `vehicle_model::shade`.
@fragment
fn fs_mesh(v: MOut) -> @location(0) vec4<f32> {
    let dist = length(v.pos);
    if (dot(v.normal, v.normal) < 0.25) {
        return vec4<f32>(fogged(v.color.rgb, dist).rgb, 1.0);
    }
    let view = -v.pos / max(dist, 1e-6);
    var n = normalize(v.normal);
    if (dot(n, view) < 0.0) { n = -n; }
    let sun = normalize(g.light.xyz);
    let diff = max(dot(n, sun), 0.0);
    let hemi = 0.5 + 0.5 * n.z;
    // (looking straight into the sun the half vector is zero: no highlight, not NaN)
    let hv = sun + view;
    let h = hv / max(length(hv), 1e-6);
    let spec = pow(max(dot(n, h), 0.0), 28.0) * v.color.a * 0.55;
    let rim = pow(1.0 - max(dot(n, view), 0.0), 3.0) * 0.15;
    let c = min(v.color.rgb * (0.30 + 0.22 * hemi + 0.58 * diff) + vec3<f32>(spec + rim), vec3<f32>(1.0));
    return fogged(c, dist);
}

// The outline: the solid's back faces (front faces are culled), grown outward on screen
// and set just behind it, so it shows only around the edges.
@vertex
fn vs_outline(v: MIn) -> MOut {
    var out: MOut;
    var c = g.view_proj * vec4<f32>(v.pos, 1.0);
    let o = g.view_proj * vec4<f32>(v.pos + v.outline * (0.01 * length(v.pos) + 1e-4), 1.0);
    let px = g.viewport.xy;
    let d = (o.xy / o.w - c.xy / c.w) * px;
    if (dot(v.outline, v.outline) > 0.25 && length(d) > 1e-6) {
        c = vec4<f32>(c.xy + normalize(d) * g.viewport.z / px * c.w, c.z * 0.9995, c.w);
    } else {
        c = vec4<f32>(c.xy, c.z * 0.9995, c.w);
    }
    out.clip = c;
    out.normal = vec3<f32>(0.0);
    out.color = vec4<f32>(0.04, 0.04, 0.05, 1.0);
    out.pos = v.pos;
    return out;
}

@fragment
fn fs_glow(v: MOut) -> @location(0) vec4<f32> {
    let f = smoothstep(g.fog.x, g.fog.y, length(v.pos));
    return vec4<f32>(mix(v.color.rgb, g.sky.rgb, f), v.color.a * (1.0 - f));
}

@group(0) @binding(0) var blit_tex: texture_2d<f32>;
@group(0) @binding(1) var blit_samp: sampler;
@group(0) @binding(2) var<uniform> blit_g: vec4<f32>;

struct BOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_blit(@builtin(vertex_index) i: u32) -> BOut {
    var out: BOut;
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    out.clip = vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    out.uv = uv;
    return out;
}

// Over what egui drew: the target holds premultiplied color, transparent where empty.
@fragment
fn fs_blit_over(v: BOut) -> @location(0) vec4<f32> {
    let c = textureSample(blit_tex, blit_samp, v.uv);
    if (blit_g.x > 0.5 && c.a > 0.0) {
        return vec4<f32>(pow(c.rgb / c.a, vec3<f32>(2.2)) * c.a, c.a);
    }
    return c;
}

@fragment
fn fs_blit(v: BOut) -> @location(0) vec4<f32> {
    let c = textureSample(blit_tex, blit_samp, v.uv);
    // The scene is in sRGB values; a target that encodes them itself gets linear ones.
    if (blit_g.x > 0.5) {
        return vec4<f32>(pow(c.rgb, vec3<f32>(2.2)), 1.0);
    }
    return vec4<f32>(c.rgb, 1.0);
}
"#;

impl Gpu {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, target_format: wgpu::TextureFormat) -> Gpu {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("terrain"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let uniform = |binding, dynamic| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: dynamic,
                min_binding_size: None,
            },
            count: None,
        };
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let sampler_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let layout = |entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries })
        };
        let globals_layout = layout(&[uniform(0, false)]);
        let tile_layout = layout(&[uniform(0, true)]);
        let tex_layout = layout(&[texture(0), sampler_entry(1)]);
        let blit_layout = layout(&[texture(0), sampler_entry(1), uniform(2, false)]);
        let pipeline_layout = |layouts: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: layouts,
                immediate_size: 0,
            })
        };
        let scene_layout = pipeline_layout(&[Some(&globals_layout), Some(&tile_layout), Some(&tex_layout)]);
        let line_layout = pipeline_layout(&[Some(&globals_layout)]);
        let blit_pl = pipeline_layout(&[Some(&blit_layout)]);

        let vertex_attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32, 2 => Float32x2, 3 => Float32x3];
        let vbuf = [Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &vertex_attrs,
        })];
        let line_attrs = wgpu::vertex_attr_array![
            0 => Float32x3, 1 => Float32, 2 => Float32x3, 3 => Float32, 4 => Float32, 5 => Unorm8x4
        ];
        let lbuf = [Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<LineVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &line_attrs,
        })];
        let mesh_attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x3, 3 => Unorm8x4];
        let mbuf = [Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<MeshVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &mesh_attrs,
        })];
        let depth = |write: bool| {
            Some(wgpu::DepthStencilState {
                format: DEPTH,
                depth_write_enabled: Some(write),
                depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                stencil: Default::default(),
                bias: Default::default(),
            })
        };
        let pipeline = |label: &str,
                        layout: &wgpu::PipelineLayout,
                        vs: &str,
                        fs: &str,
                        buffers: &[Option<wgpu::VertexBufferLayout>],
                        topology: wgpu::PrimitiveTopology,
                        depth_stencil: Option<wgpu::DepthStencilState>,
                        format: wgpu::TextureFormat,
                        blend: Option<wgpu::BlendState>,
                        samples: u32,
                        cull_mode: Option<wgpu::Face>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: wgpu::PrimitiveState { topology, cull_mode, ..Default::default() },
                depth_stencil,
                multisample: wgpu::MultisampleState { count: samples, ..Default::default() },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let tri = wgpu::PrimitiveTopology::TriangleList;
        let terrain = pipeline(
            "terrain",
            &scene_layout,
            "vs_terrain",
            "fs_terrain",
            &vbuf,
            tri,
            depth(true),
            COLOR,
            None,
            MSAA,
            None,
        );
        let wire = pipeline(
            "terrain wire",
            &scene_layout,
            "vs_terrain",
            "fs_wire",
            &vbuf,
            wgpu::PrimitiveTopology::LineList,
            depth(true),
            COLOR,
            None,
            MSAA,
            None,
        );
        let lines = pipeline(
            "lines",
            &line_layout,
            "vs_line",
            "fs_line",
            &lbuf,
            tri,
            depth(false),
            COLOR,
            Some(wgpu::BlendState::ALPHA_BLENDING),
            MSAA,
            None,
        );
        let mesh =
            pipeline("vehicle", &line_layout, "vs_mesh", "fs_mesh", &mbuf, tri, depth(true), COLOR, None, MSAA, None);
        let outline = pipeline(
            "vehicle outline",
            &line_layout,
            "vs_outline",
            "fs_mesh",
            &mbuf,
            tri,
            depth(true),
            COLOR,
            None,
            MSAA,
            Some(wgpu::Face::Front),
        );
        let glow = pipeline(
            "vehicle glow",
            &line_layout,
            "vs_mesh",
            "fs_glow",
            &mbuf,
            tri,
            depth(false),
            COLOR,
            Some(wgpu::BlendState::ALPHA_BLENDING),
            MSAA,
            None,
        );
        let blit = pipeline("blit", &blit_pl, "vs_blit", "fs_blit", &[], tri, None, target_format, None, 1, None);
        let blit_over = pipeline(
            "blit over",
            &blit_pl,
            "vs_blit",
            "fs_blit_over",
            &[],
            tri,
            None,
            target_format,
            Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            1,
            None,
        );

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        // Uploaded now: without the queue its one pixel would stay [0, 0, 0, 0].
        let white = Self::texture(device, Some(queue), &image::RgbaImage::from_pixel(1, 1, image::Rgba([255; 4])));
        let blank = Self::texture_bg(device, &tex_layout, &sampler, &white);
        Gpu {
            terrain,
            wire,
            lines,
            mesh,
            outline,
            glow,
            blit,
            blit_over,
            globals_layout,
            tile_layout,
            tex_layout,
            blit_layout,
            sampler,
            blank,
            indices: HashMap::new(),
            slots: HashMap::new(),
            srgb_out: target_format.is_srgb(),
        }
    }

    fn slot(&self, device: &wgpu::Device) -> Slot {
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.globals_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() }],
        });
        let (tile_buf, tile_bg) = Self::tile_buffer(device, &self.tile_layout, 256);
        Slot {
            globals,
            globals_bg,
            tile_buf,
            tile_cap: 256,
            tile_bg,
            tile_bytes: Vec::new(),
            tiles: HashMap::new(),
            generation: u64::MAX,
            line_buf: Self::vertex_buffer(device, 6 * 1024 * std::mem::size_of::<LineVertex>() as u64),
            line_cap: 6 * 1024,
            solid_buf: Self::vertex_buffer(device, 4096 * std::mem::size_of::<MeshVertex>() as u64),
            solid_cap: 4096,
            glow_buf: Self::vertex_buffer(device, 4096 * std::mem::size_of::<MeshVertex>() as u64),
            glow_cap: 4096,
            target: None,
            overlay: false,
        }
    }

    fn tile_buffer(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, cap: u64) -> (wgpu::Buffer, wgpu::BindGroup) {
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tile offsets"),
            size: cap * TILE_STRIDE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &buf,
                    offset: 0,
                    size: std::num::NonZeroU64::new(16),
                }),
            }],
        });
        (buf, bg)
    }

    fn vertex_buffer(device: &wgpu::Device, size: u64) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lines"),
            size,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn texture(device: &wgpu::Device, queue: Option<&wgpu::Queue>, img: &image::RgbaImage) -> wgpu::Texture {
        let size = wgpu::Extent3d { width: img.width(), height: img.height(), depth_or_array_layers: 1 };
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COLOR,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        if let Some(q) = queue {
            q.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                img.as_raw(),
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * img.width()), rows_per_image: None },
                size,
            );
        }
        tex
    }

    fn texture_bg(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        tex: &wgpu::Texture,
    ) -> wgpu::BindGroup {
        let view = tex.create_view(&Default::default());
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
            ],
        })
    }

    fn target(&self, device: &wgpu::Device, size: [u32; 2]) -> Target {
        let ext = wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 };
        let make = |format, usage, sample_count| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("3d target"),
                    size: ext,
                    mip_level_count: 1,
                    sample_count,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let msaa = make(COLOR, wgpu::TextureUsages::RENDER_ATTACHMENT, MSAA);
        let color = make(COLOR, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING, 1);
        let depth = make(DEPTH, wgpu::TextureUsages::RENDER_ATTACHMENT, MSAA);
        let flag = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("blit"),
            contents: bytes_of(&[if self.srgb_out { 1.0f32 } else { 0.0 }, 0.0, 0.0, 0.0]),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let blit = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.blit_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&color) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                wgpu::BindGroupEntry { binding: 2, resource: flag.as_entire_binding() },
            ],
        });
        Target { size, msaa, color, depth, blit }
    }

    fn indices(&mut self, device: &wgpu::Device, n: u32) {
        self.indices.entry(n).or_insert_with(|| {
            let (tri, lines) = (mesh::triangles(n), mesh::lines(n));
            let buf = |v: &[u32]| {
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("tile indices"),
                    contents: bytes_of(v),
                    usage: wgpu::BufferUsages::INDEX,
                })
            };
            (buf(&tri), tri.len() as u32, buf(&lines), lines.len() as u32)
        });
    }
}

/// The paint callback: everything is drawn in `prepare`, offscreen; `paint` copies it.
pub struct Callback {
    pub instance: Instance,
    pub scene: Arc<Scene>,
    /// The target size in pixels.
    pub size: [u32; 2],
}

impl CallbackTrait for Callback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen: &ScreenDescriptor,
        encoder: &mut wgpu::CommandEncoder,
        res: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let Some(gpu) = res.get_mut::<Gpu>() else { return Vec::new() };
        let s = &self.scene;
        // This view's slot, out of the map while it is filled (put back at the end).
        let mut slot = gpu.slots.remove(&self.instance).unwrap_or_else(|| gpu.slot(device));
        if slot.generation != s.generation {
            slot.tiles.clear();
            slot.generation = s.generation;
        }
        for id in &s.evict {
            slot.tiles.remove(id);
        }
        let mut confirmed = Vec::new();
        for (id, m, img) in &s.uploads {
            let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tile"),
                contents: Vertex::bytes(&m.vertices),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let texture = match img {
                Some(img) => {
                    let tex = Gpu::texture(device, Some(queue), img);
                    Gpu::texture_bg(device, &gpu.tex_layout, &gpu.sampler, &tex)
                }
                None => gpu.blank.clone(),
            };
            gpu.indices(device, m.n);
            slot.tiles.insert(*id, GpuTile { vertices, texture });
            confirmed.push(*id);
        }
        s.confirmed.lock().unwrap().extend(confirmed);
        for &(_, n, _) in &s.tiles {
            gpu.indices(device, n);
        }
        if slot.target.as_ref().is_none_or(|t| t.size != self.size) {
            slot.target = Some(gpu.target(device, self.size));
        }
        queue.write_buffer(&slot.globals, 0, bytes_of(&[s.globals]));
        // Per-tile offsets, 256 bytes apart.
        if s.tiles.len() as u64 > slot.tile_cap {
            let cap = (s.tiles.len() as u64).next_power_of_two();
            (slot.tile_buf, slot.tile_bg) = Gpu::tile_buffer(device, &gpu.tile_layout, cap);
            slot.tile_cap = cap;
        }
        let offsets = &mut slot.tile_bytes;
        offsets.clear();
        offsets.resize(s.tiles.len() * TILE_STRIDE as usize, 0);
        for (k, (_, _, o)) in s.tiles.iter().enumerate() {
            let at = k * TILE_STRIDE as usize;
            offsets[at..at + 16].copy_from_slice(bytes_of(&[o[0], o[1], o[2], 0.0]));
        }
        if !offsets.is_empty() {
            queue.write_buffer(&slot.tile_buf, 0, offsets);
        }
        if s.lines.len() as u64 > slot.line_cap {
            slot.line_cap = (s.lines.len() as u64).next_power_of_two();
            slot.line_buf = Gpu::vertex_buffer(device, slot.line_cap * std::mem::size_of::<LineVertex>() as u64);
        }
        if !s.lines.is_empty() {
            queue.write_buffer(&slot.line_buf, 0, bytes_of(&s.lines));
        }
        let size = std::mem::size_of::<MeshVertex>() as u64;
        for (v, buf, cap) in
            [(&s.solid, &mut slot.solid_buf, &mut slot.solid_cap), (&s.glow, &mut slot.glow_buf, &mut slot.glow_cap)]
        {
            if v.len() as u64 > *cap {
                *cap = (v.len() as u64).next_power_of_two();
                *buf = Gpu::vertex_buffer(device, *cap * size);
            }
            if !v.is_empty() {
                queue.write_buffer(buf, 0, bytes_of(v));
            }
        }

        let target = slot.target.as_ref().expect("made above");
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("3d view"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.msaa,
                    depth_slice: None,
                    resolve_target: Some(&target.color),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: s.clear[0],
                            g: s.clear[1],
                            b: s.clear[2],
                            a: s.clear[3],
                        }),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &target.depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Discard }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(if s.wireframe { &gpu.wire } else { &gpu.terrain });
            pass.set_bind_group(0, &slot.globals_bg, &[]);
            for (k, (id, n, _)) in s.tiles.iter().enumerate() {
                let (Some(t), Some(ix)) = (slot.tiles.get(id), gpu.indices.get(n)) else { continue };
                pass.set_bind_group(1, &slot.tile_bg, &[(k as u64 * TILE_STRIDE) as u32]);
                pass.set_bind_group(2, &t.texture, &[]);
                pass.set_vertex_buffer(0, t.vertices.slice(..));
                if s.wireframe {
                    pass.set_index_buffer(ix.2.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..ix.3, 0, 0..1);
                } else {
                    pass.set_index_buffer(ix.0.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..ix.1, 0, 0..1);
                }
            }
            if !s.lines.is_empty() {
                pass.set_pipeline(&gpu.lines);
                pass.set_bind_group(0, &slot.globals_bg, &[]);
                pass.set_vertex_buffer(0, slot.line_buf.slice(..));
                pass.draw(0..s.lines.len() as u32, 0..1);
            }
            if !s.solid.is_empty() {
                pass.set_bind_group(0, &slot.globals_bg, &[]);
                pass.set_vertex_buffer(0, slot.solid_buf.slice(..));
                pass.set_pipeline(&gpu.mesh);
                pass.draw(0..s.solid.len() as u32, 0..1);
                pass.set_pipeline(&gpu.outline);
                pass.draw(0..s.solid.len() as u32, 0..1);
            }
            if !s.glow.is_empty() {
                pass.set_pipeline(&gpu.glow);
                pass.set_bind_group(0, &slot.globals_bg, &[]);
                pass.set_vertex_buffer(0, slot.glow_buf.slice(..));
                pass.draw(0..s.glow.len() as u32, 0..1);
            }
        }
        slot.overlay = s.overlay;
        gpu.slots.insert(self.instance, slot);
        Vec::new()
    }

    fn paint(&self, _info: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, res: &CallbackResources) {
        let Some(gpu) = res.get::<Gpu>() else { return };
        let Some(slot) = gpu.slots.get(&self.instance) else { return };
        let Some(t) = slot.target.as_ref() else { return };
        pass.set_pipeline(if slot.overlay { &gpu.blit_over } else { &gpu.blit });
        pass.set_bind_group(0, &t.blit, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// Make the GPU resources once, for the renderer eframe runs on.
pub fn init(rs: &egui_wgpu::RenderState) {
    let mut r = rs.renderer.write();
    if r.callback_resources.get::<Gpu>().is_none() {
        let gpu = Gpu::new(&rs.device, &rs.queue, rs.target_format);
        r.callback_resources.insert(gpu);
    }
}
