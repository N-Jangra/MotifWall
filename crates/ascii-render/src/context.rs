//! Shared Multi-Monitor, Multi-Source `wgpu` GPU Context (`AsciiGpuContext`).
//! Uses ONE `wgpu::Device` and ONE `Queue` to drive N desktop monitor surfaces with:
//!   - Deduplicated GPU media textures (`media_textures` keyed by `source_key`)
//!   - Deduplicated GPU font atlases (`atlas_textures` keyed by `(ramp, font_path)`)
//!   - Per-monitor GPU Transitions (`prev_source_key` + `TransitionStyle`: Crossfade / MatrixCascade / GlitchScramble)
//!   - Per-monitor `render_surface(monitor_id, ...)` for true 0% GPU static/paused idling!

use crate::atlas::FontAtlas;
use crate::renderer::AsciiUniforms;
use anyhow::{anyhow, Context, Result};
use ascii_core::{AsciiSettings, TransitionStyle};
use log::info;
use raw_window_handle::{RawDisplayHandle, RawWindowHandle};
use std::collections::{HashMap, HashSet};
use std::path::Path;

const DEFAULT_SOURCE_KEY: &str = "__default__";

struct MediaTexSlot {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    size: (u32, u32),
}

struct AtlasTexSlot {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    ramp_count: u32,
    total_glyphs: u32,
}

/// The cell pass renders into these: one texel per character.
struct CellTargets {
    size: (u32, u32),
    fg: wgpu::TextureView,
    bg: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

const CELL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// One configured monitor swapchain managed by `AsciiGpuContext`.
pub struct MonitorSurface {
    pub id: String,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    uniform_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    cells: Option<CellTargets>,
    source_key: String,
    prev_source_key: String,
    atlas_key: String,
    /// Virtual canvas UV sub-rectangle `[offset_x, offset_y, scale_x, scale_y]`.
    pub uv_rect: [f32; 4],
    pub virtual_resolution: Option<(u32, u32)>,
}

/// Multi-monitor, multi-source shared GPU renderer.
pub struct AsciiGpuContext {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface_format: wgpu::TextureFormat,
    pipeline: wgpu::RenderPipeline,
    cell_pipeline: wgpu::RenderPipeline,
    cell_layout: wgpu::BindGroupLayout,
    bind_group_layout: wgpu::BindGroupLayout,
    media_sampler: wgpu::Sampler,
    atlas_sampler: wgpu::Sampler,
    media_textures: HashMap<String, MediaTexSlot>,
    atlas_textures: HashMap<String, AtlasTexSlot>,
    default_atlas_key: String,
    surfaces: HashMap<String, MonitorSurface>,
}

use ascii_core::drivers::{gpu_choice, wallpaper_drivers, GpuChoice, DRIVERS};

fn make_atlas_key(ramp: &str, font_path: Option<&str>) -> String {
    format!("{}::{}", ramp, font_path.unwrap_or(""))
}

impl AsciiGpuContext {
    /// Creates a shared GPU context compatible with the first raw monitor surface,
    /// then registers that initial surface under `initial_id`.
    ///
    /// # Safety
    /// The caller must ensure `raw_display` and `raw_window` remain valid for the
    /// lifetime of the registered surface (until `remove_surface` or context drop).
    pub unsafe fn new_with_initial_surface(
        initial_id: String,
        raw_display: RawDisplayHandle,
        raw_window: RawWindowHandle,
        width: u32,
        height: u32,
        settings: &AsciiSettings,
    ) -> Result<Self> {
        let start = |backends| -> Result<_> {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends,
                ..Default::default()
            });
            let surface = instance
                .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                    raw_display_handle: raw_display,
                    raw_window_handle: raw_window,
                })
                .context("Failed to create initial wgpu surface from raw OS handles")?;
            let adapter =
                crate::pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: if gpu_choice() == GpuChoice::Dedicated {
                        wgpu::PowerPreference::HighPerformance
                    } else {
                        wgpu::PowerPreference::LowPower
                    },
                    compatible_surface: Some(&surface),
                    force_fallback_adapter: false,
                }))
                .ok_or_else(|| {
                    anyhow!("No compatible GPU adapter found for desktop wallpaper surface")
                })?;
            Ok((instance, surface, adapter))
        };
        // Every installed Vulkan driver is otherwise loaded, for cards this
        // computer does not have, at tens of megabytes. If the narrow choice
        // finds nothing, everything is tried as before.
        let narrowed = wallpaper_drivers().filter(|_| std::env::var_os(DRIVERS).is_none());
        let first = narrowed.and_then(|names| {
            std::env::set_var(DRIVERS, names);
            let found = start(wgpu::Backends::VULKAN);
            // Not for the players and decoders started later.
            std::env::remove_var(DRIVERS);
            found.ok()
        });
        let (instance, initial_surface, adapter) = match first {
            Some(found) => found,
            None => start(wgpu::Backends::all())?,
        };

        info!(
            "MotifWall Multi-Monitor GPU adapter: {:?}",
            adapter.get_info()
        );

        let (device, queue) = crate::pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("motifwall-shared-device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: wgpu::MemoryHints::MemoryUsage, // about 60 MB less, same frame rate
            },
            None,
        ))
        .context("Failed to create shared wgpu device")?;

        let caps = initial_surface.get_capabilities(&adapter);
        let surface_format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .unwrap_or(caps.formats[0]);

        let media_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shared-media-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let atlas_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shared-atlas-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let mut media_textures = HashMap::new();
        let (def_tex, def_view) = create_rgba_tex(&device, &queue, 2, 2, &[0u8; 16]);
        media_textures.insert(
            DEFAULT_SOURCE_KEY.to_string(),
            MediaTexSlot {
                texture: def_tex,
                view: def_view,
                size: (2, 2),
            },
        );

        let default_atlas_key =
            make_atlas_key(settings.ramp.as_str(), settings.font_path.as_deref());
        let font_path = settings.font_path.as_deref().map(Path::new);
        let atlas = FontAtlas::build(settings.ramp.as_str(), font_path)?;
        let (a_tex, a_view) = create_atlas_tex(&device, &queue, &atlas);
        let mut atlas_textures = HashMap::new();
        atlas_textures.insert(
            default_atlas_key.clone(),
            AtlasTexSlot {
                _texture: a_tex,
                view: a_view,
                ramp_count: atlas.ramp_count,
                total_glyphs: atlas.total_glyphs,
            },
        );

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shared-ascii-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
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
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shared-ascii-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });

        let cell_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let cell_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ascii-cells-bgl"),
            entries: &[cell_entry(0), cell_entry(1)],
        });
        let make_pipeline = |layouts: &[&wgpu::BindGroupLayout], entry: &str, formats: &[wgpu::TextureFormat]| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(entry),
                bind_group_layouts: layouts,
                push_constant_ranges: &[],
            });
            let targets: Vec<_> = formats
                .iter()
                .map(|&format| Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                }))
                .collect();
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: "vs_main",
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: entry,
                    targets: &targets,
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            })
        };
        let pipeline = make_pipeline(&[&bind_group_layout, &cell_layout], "fs_main", &[surface_format]);
        let cell_pipeline = make_pipeline(&[&bind_group_layout], "fs_cells", &[CELL_FORMAT, CELL_FORMAT]);

        let mut ctx = Self {
            instance,
            adapter,
            device,
            queue,
            surface_format,
            pipeline,
            cell_pipeline,
            cell_layout,
            bind_group_layout,
            media_sampler,
            atlas_sampler,
            media_textures,
            atlas_textures,
            default_atlas_key,
            surfaces: HashMap::new(),
        };

        ctx.register_surface_inner(initial_id, initial_surface, width, height);
        Ok(ctx)
    }

    /// Adds an additional monitor surface to the shared GPU context.
    ///
    /// # Safety
    /// Raw handles must remain valid while registered in `AsciiGpuContext`.
    pub unsafe fn add_surface(
        &mut self,
        id: String,
        raw_display: RawDisplayHandle,
        raw_window: RawWindowHandle,
        width: u32,
        height: u32,
    ) -> Result<()> {
        let surface = self
            .instance
            .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: raw_display,
                raw_window_handle: raw_window,
            })
            .with_context(|| format!("Failed to create wgpu surface for monitor '{id}'"))?;
        self.register_surface_inner(id, surface, width, height);
        Ok(())
    }

    fn register_surface_inner(
        &mut self,
        id: String,
        surface: wgpu::Surface<'static>,
        width: u32,
        height: u32,
    ) {
        let caps = surface.get_capabilities(&self.adapter);
        let format = if caps.formats.contains(&self.surface_format) {
            self.surface_format
        } else {
            caps.formats[0]
        };

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: width.max(1),
            height: height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            // Preserve shader alpha so the top-layer ASCII can sit over the
            // apps underneath instead of repainting the whole desktop.
            alpha_mode: if caps
                .alpha_modes
                .contains(&wgpu::CompositeAlphaMode::PreMultiplied)
            {
                wgpu::CompositeAlphaMode::PreMultiplied
            } else {
                caps.alpha_modes[0]
            },
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&self.device, &config);

        let uniform_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("monitor-uniforms"),
            size: std::mem::size_of::<AsciiUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let source_key = DEFAULT_SOURCE_KEY.to_string();
        let atlas_key = self.default_atlas_key.clone();
        let m_view = &self.media_textures[&source_key].view;
        let a_view = &self.atlas_textures[&atlas_key].view;

        let bind_group = make_bg(
            &self.device,
            &self.bind_group_layout,
            &uniform_buffer,
            m_view,
            &self.media_sampler,
            a_view,
            &self.atlas_sampler,
            m_view,
        );

        self.surfaces.insert(
            id.clone(),
            MonitorSurface {
                id,
                surface,
                config,
                uniform_buffer,
                bind_group,
                cells: None,
                source_key: source_key.clone(),
                prev_source_key: source_key,
                atlas_key,
                uv_rect: [0.0, 0.0, 1.0, 1.0],
                virtual_resolution: None,
            },
        );
    }

    pub fn remove_surface(&mut self, id: &str) {
        self.surfaces.remove(id);
    }

    pub fn surface_ids(&self) -> Vec<String> {
        self.surfaces.keys().cloned().collect()
    }

    pub fn set_surface_span(
        &mut self,
        id: &str,
        uv_rect: [f32; 4],
        virtual_resolution: Option<(u32, u32)>,
    ) {
        if let Some(ms) = self.surfaces.get_mut(id) {
            ms.uv_rect = uv_rect;
            ms.virtual_resolution = virtual_resolution;
        }
    }

    pub fn resize_surface(&mut self, id: &str, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        if let Some(ms) = self.surfaces.get_mut(id) {
            if ms.config.width != width || ms.config.height != height {
                ms.config.width = width;
                ms.config.height = height;
                ms.surface.configure(&self.device, &ms.config);
            }
        }
    }

    fn ensure_media_slot(&mut self, source_key: &str) {
        if !self.media_textures.contains_key(source_key) {
            let (tex, view) = create_rgba_tex(&self.device, &self.queue, 2, 2, &[0u8; 16]);
            self.media_textures.insert(
                source_key.to_string(),
                MediaTexSlot {
                    texture: tex,
                    view,
                    size: (2, 2),
                },
            );
        }
    }

    /// Binds one monitor surface to current + optional outgoing (`prev_source_key`) media sources and ASCII ramp/font.
    pub fn set_surface_binding_with_prev(
        &mut self,
        monitor_id: &str,
        source_key: &str,
        prev_source_key: Option<&str>,
        ramp: &str,
        font_path: Option<&str>,
    ) -> Result<()> {
        self.ensure_media_slot(source_key);
        let prev_key = prev_source_key.unwrap_or(source_key);
        self.ensure_media_slot(prev_key);

        let atlas_key = make_atlas_key(ramp, font_path);
        if !self.atlas_textures.contains_key(&atlas_key) {
            let atlas = FontAtlas::build(ramp, font_path.map(Path::new))?;
            let (tex, view) = create_atlas_tex(&self.device, &self.queue, &atlas);
            self.atlas_textures.insert(
                atlas_key.clone(),
                AtlasTexSlot {
                    _texture: tex,
                    view,
                    ramp_count: atlas.ramp_count,
                    total_glyphs: atlas.total_glyphs,
                },
            );
        }

        let needs_bg = self
            .surfaces
            .get(monitor_id)
            .map(|ms| {
                ms.source_key != source_key
                    || ms.prev_source_key != prev_key
                    || ms.atlas_key != atlas_key
            })
            .unwrap_or(false);

        if needs_bg {
            if let Some(ms) = self.surfaces.get_mut(monitor_id) {
                ms.source_key = source_key.to_string();
                ms.prev_source_key = prev_key.to_string();
                ms.atlas_key = atlas_key;
                let m_view = &self.media_textures[&ms.source_key].view;
                let p_view = &self.media_textures[&ms.prev_source_key].view;
                let a_view = &self.atlas_textures[&ms.atlas_key].view;
                ms.bind_group = make_bg(
                    &self.device,
                    &self.bind_group_layout,
                    &ms.uniform_buffer,
                    m_view,
                    &self.media_sampler,
                    a_view,
                    &self.atlas_sampler,
                    p_view,
                );
            }
        }
        Ok(())
    }

    pub fn set_surface_binding(
        &mut self,
        monitor_id: &str,
        source_key: &str,
        ramp: &str,
        font_path: Option<&str>,
    ) -> Result<()> {
        self.set_surface_binding_with_prev(monitor_id, source_key, None, ramp, font_path)
    }

    pub fn upload_source_frame(&mut self, source_key: &str, width: u32, height: u32, rgba: &[u8]) {
        if width == 0 || height == 0 || rgba.len() < (width * height * 4) as usize {
            return;
        }
        let reallocate = self
            .media_textures
            .get(source_key)
            .map(|slot| slot.size != (width, height))
            .unwrap_or(true);

        if reallocate {
            let (tex, view) = create_rgba_tex(&self.device, &self.queue, width, height, rgba);
            self.media_textures.insert(
                source_key.to_string(),
                MediaTexSlot {
                    texture: tex,
                    view,
                    size: (width, height),
                },
            );
            self.rebuild_bind_groups_for_source(source_key);
        } else if let Some(slot) = self.media_textures.get(source_key) {
            self.queue.write_texture(
                wgpu::ImageCopyTexture {
                    texture: &slot.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                rgba,
                wgpu::ImageDataLayout {
                    offset: 0,
                    bytes_per_row: Some(4 * width),
                    rows_per_image: Some(height),
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    pub fn upload_frame(&mut self, width: u32, height: u32, rgba: &[u8]) {
        self.upload_source_frame(DEFAULT_SOURCE_KEY, width, height, rgba);
    }

    pub fn prune_unused_sources(&mut self, active_keys: &HashSet<String>) {
        self.media_textures
            .retain(|k, _| k == DEFAULT_SOURCE_KEY || active_keys.contains(k));
        // Character sets and fonts that no screen uses any more.
        let (surfaces, default) = (&self.surfaces, &self.default_atlas_key);
        self.atlas_textures
            .retain(|k, _| k == default || surfaces.values().any(|s| &s.atlas_key == k));
    }

    fn rebuild_bind_groups_for_source(&mut self, source_key: &str) {
        for ms in self.surfaces.values_mut() {
            if ms.source_key == source_key || ms.prev_source_key == source_key {
                if let (Some(m_slot), Some(p_slot), Some(a_slot)) = (
                    self.media_textures.get(&ms.source_key),
                    self.media_textures.get(&ms.prev_source_key),
                    self.atlas_textures.get(&ms.atlas_key),
                ) {
                    ms.bind_group = make_bg(
                        &self.device,
                        &self.bind_group_layout,
                        &ms.uniform_buffer,
                        &m_slot.view,
                        &self.media_sampler,
                        &a_slot.view,
                        &self.atlas_sampler,
                        &p_slot.view,
                    );
                }
            }
        }
    }

    /// Renders a SINGLE monitor surface with optional GPU transition progress & style.
    pub fn render_surface_with_transition(
        &mut self,
        monitor_id: &str,
        time_sec: f32,
        settings: &AsciiSettings,
        transition_progress: f32,
        transition_style: TransitionStyle,
    ) -> Result<()> {
        let Some(ms) = self.surfaces.get_mut(monitor_id) else {
            return Ok(());
        };
        let Some(m_slot) = self.media_textures.get(&ms.source_key) else {
            return Ok(());
        };
        let p_slot = self
            .media_textures
            .get(&ms.prev_source_key)
            .unwrap_or(m_slot);
        let Some(a_slot) = self.atlas_textures.get(&ms.atlas_key) else {
            return Ok(());
        };

        let pal = settings.active_palette();
        let cell_w = settings.cell_width_px.clamp(4.0, 48.0);
        let cell_h = (cell_w * settings.cell_aspect).clamp(6.0, 96.0);

        let uniforms = AsciiUniforms {
            resolution: [
                ms.config.width as f32,
                ms.config.height as f32,
                m_slot.size.0 as f32,
                m_slot.size.1 as f32,
            ],
            prev_resolution: [
                p_slot.size.0 as f32,
                p_slot.size.1 as f32,
                transition_progress.clamp(0.0, 1.0),
                transition_style as u32 as f32,
            ],
            grid: [
                cell_w,
                cell_h,
                a_slot.ramp_count as f32,
                a_slot.total_glyphs as f32,
            ],
            params0: [
                time_sec,
                settings.contrast,
                settings.gamma,
                settings.brightness,
            ],
            params1: [
                settings.color_mode as u32 as f32,
                settings.fit_mode as u32 as f32,
                if settings.edge_aware {
                    settings.edge_threshold
                } else {
                    0.0
                },
                if settings.scanlines { 1.0 } else { 0.0 },
            ],
            params2: [
                settings.bloom_strength,
                settings.effect as u32 as f32,
                if settings.plain_video { 1.0 } else { 0.0 },
                0.0,
            ],
            bg_color: [
                settings.background_rgb[0],
                settings.background_rgb[1],
                settings.background_rgb[2],
                settings.bg_tint_mix,
            ],
            uv_rect: ms.uv_rect,
            col1: pal.c1,
            col2: pal.c2,
            col3: pal.c3,
            col4: pal.c4,
        };

        self.queue
            .write_buffer(&ms.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));

        let frame = match ms.surface.get_current_texture() {
            Ok(f) => f,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                ms.surface.configure(&self.device, &ms.config);
                return Ok(());
            }
            Err(wgpu::SurfaceError::Timeout) => return Ok(()),
            Err(e) => return Err(anyhow!("Surface '{}' acquire error: {e}", ms.id)),
        };

        // One texel per character, rebuilt when the grid changes.
        let size = (
            (ms.config.width as f32 / cell_w).ceil().max(1.0) as u32,
            (ms.config.height as f32 / cell_h.max(6.0)).ceil().max(1.0) as u32,
        );
        if ms.cells.as_ref().map(|c| c.size) != Some(size) {
            ms.cells = Some(make_cells(&self.device, &self.cell_layout, size));
        }
        let Some(cells) = ms.cells.as_ref() else {
            return Ok(());
        };

        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("monitor-encoder"),
            });

        let attachment = |view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })
        };
        if !settings.plain_video {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("cell-pass"),
                color_attachments: &[attachment(&cells.fg), attachment(&cells.bg)],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.cell_pipeline);
            pass.set_bind_group(0, &ms.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("monitor-ascii-pass"),
                color_attachments: &[attachment(&view)],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &ms.bind_group, &[]);
            pass.set_bind_group(1, &cells.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }

        self.queue.submit(std::iter::once(encoder.finish()));
        frame.present();
        Ok(())
    }

    pub fn render_surface(
        &mut self,
        monitor_id: &str,
        time_sec: f32,
        settings: &AsciiSettings,
    ) -> Result<()> {
        self.render_surface_with_transition(
            monitor_id,
            time_sec,
            settings,
            1.0,
            TransitionStyle::None,
        )
    }

    pub fn render_all(&mut self, time_sec: f32, settings: &AsciiSettings) -> Result<()> {
        let ids: Vec<String> = self.surfaces.keys().cloned().collect();
        for id in ids {
            self.render_surface(&id, time_sec, settings)?;
        }
        Ok(())
    }
}

fn make_cells(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    size: (u32, u32),
) -> CellTargets {
    let target = || {
        device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("ascii-cells"),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: CELL_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default())
    };
    let (fg, bg) = (target(), target());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ascii-cells-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&fg),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&bg),
            },
        ],
    });
    CellTargets { size, fg, bg, bind_group }
}

fn create_rgba_tex(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> (wgpu::Texture, wgpu::TextureView) {
    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("shared-media-tex"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::ImageCopyTexture {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        rgba,
        wgpu::ImageDataLayout {
            offset: 0,
            bytes_per_row: Some(4 * width),
            rows_per_image: Some(height),
        },
        size,
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn create_atlas_tex(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    atlas: &FontAtlas,
) -> (wgpu::Texture, wgpu::TextureView) {
    let size = wgpu::Extent3d {
        width: atlas.width,
        height: atlas.height,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("shared-atlas-tex"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::ImageCopyTexture {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &atlas.pixels,
        wgpu::ImageDataLayout {
            offset: 0,
            bytes_per_row: Some(atlas.width),
            rows_per_image: Some(atlas.height),
        },
        size,
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

#[allow(clippy::too_many_arguments)]
fn make_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniform_buffer: &wgpu::Buffer,
    media_view: &wgpu::TextureView,
    media_sampler: &wgpu::Sampler,
    atlas_view: &wgpu::TextureView,
    atlas_sampler: &wgpu::Sampler,
    prev_media_view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("shared-ascii-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(media_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(media_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(atlas_view),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::Sampler(atlas_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(prev_media_view),
            },
        ],
    })
}
