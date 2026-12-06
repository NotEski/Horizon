//! Weather's unsplit quads, using the entity atlas/lightmap resources.
use crate::weather::{Time, Vertex};

pub struct Weather {
    pipeline: wgpu::RenderPipeline,
    /// The layouts of groups 0 (the entities') and 1 (the fall clock), for a native pack's
    /// weather pipeline.
    pub entity_layout: wgpu::BindGroupLayout,
    pub time_layout: wgpu::BindGroupLayout,
    group: wgpu::BindGroup,
    uniform: wgpu::Buffer,
    vertices: wgpu::Buffer,
    capacity: usize,
    count: u32,
}
impl Weather {
    /// The weather's pipeline onto a frame of `format`, holding linear light when `linear`.
    pub fn new(
        device: &wgpu::Device,
        (format, linear): (wgpu::TextureFormat, bool),
        entities: &wgpu::BindGroupLayout,
        shader: &wgpu::ShaderModule,
    ) -> Self {
        let bindings = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Weather time"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Weather layout"),
            bind_group_layouts: &[Some(entities), Some(&bindings)],
            ..Default::default()
        });
        let attributes = wgpu::vertex_attr_array![0=>Float32x3,1=>Float32x2,2=>Float32x4,
            3=>Float32x4,4=>Uint32x4,5=>Unorm8x4,6=>Uint8x4,7=>Uint32];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Weather"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_weather"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &attributes,
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: Some(depth_stencil()),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs_weather"),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: &super::linear_blend::frame_constants(format, linear),
                    ..Default::default()
                },
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Weather time"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Weather time"),
            layout: &bindings,
            entries: &[wgpu::BindGroupEntry {
                binding: 1,
                resource: uniform.as_entire_binding(),
            }],
        });
        Self {
            pipeline,
            entity_layout: entities.clone(),
            time_layout: bindings,
            group,
            uniform,
            vertices: Self::buffer(device, 4),
            capacity: 4,
            count: 0,
        }
    }
    fn buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Weather vertices"),
            size: (capacity * std::mem::size_of::<Vertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        uploads: &mut super::upload::Uploads,
        vertices: &[Vertex],
        time: Time,
    ) {
        self.count = vertices.len() as u32;
        if vertices.is_empty() {
            return;
        }
        if vertices.len() > self.capacity {
            let capacity = vertices.len().next_power_of_two();
            let kind = super::frame_targets::Kind::Buffers;
            // Without the room (#13624) the frame draws no weather, and the old buffer stays.
            let Some(buffer) =
                super::frame_targets::made(device, kind, || Self::buffer(device, capacity))
            else {
                self.count = 0;
                return;
            };
            self.capacity = capacity;
            self.vertices = buffer;
        }
        uploads.buffer(encoder, &self.vertices, 0, bytemuck::cast_slice(vertices));
        uploads.buffer(encoder, &self.uniform, 0, bytemuck::bytes_of(&time));
    }
    /// The classic pipeline, for its layouts.
    pub fn pipeline(&self) -> &wgpu::RenderPipeline {
        &self.pipeline
    }
    /// `draw` with another pipeline of the same layouts and vertex format.
    pub fn draw_with(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        pipeline: &wgpu::RenderPipeline,
        entities: &wgpu::BindGroup,
    ) {
        self.draw_bound(pass, entities, |pass| pass.set_pipeline(pipeline));
    }
    /// Draws the streaks.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>, entities: &wgpu::BindGroup) {
        self.draw_bound(pass, entities, |pass| pass.set_pipeline(&self.pipeline));
    }
    /// Draws the streaks, if any, through the pipeline `bind` sets with any groups of its own
    /// beyond 0 and 1.
    pub fn draw_bound(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        entities: &wgpu::BindGroup,
        bind: impl FnOnce(&mut wgpu::RenderPass<'_>),
    ) {
        if self.count == 0 {
            return;
        }
        bind(pass);
        pass.set_bind_group(0, entities, &[]);
        pass.set_bind_group(1, &self.group, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        // The renderer binds the shared triangle-list quad indices.
        pass.draw_indexed(0..self.count / 4 * 6, 0, 0..1);
    }
}

/// RenderPipelines.WEATHER: depth-tested, but no depth write, so the water
/// and glass drawn behind the rain still show through it.
fn depth_stencil() -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: wgpu::TextureFormat::Depth32Float,
        depth_write_enabled: Some(false),
        depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
        stencil: Default::default(),
        bias: Default::default(),
    }
}

/// The entries around a native pack's `weather`: Horizon's weather vertex, then the texture
/// as `fs_weather` reads it, handed to the pack with the light and the position.
const NATIVE_ENTRIES: &str = "
struct HorizonWeatherOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) rect: vec4<f32>,
    @location(3) light: vec2<f32>,
    @location(4) position: vec3<f32>,
    @location(5) @interpolate(flat) snow: u32,
}
@vertex fn horizon_weather_vs(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>,
    @location(2) rect: vec4<f32>, @location(3) animation: vec4<f32>,
    @location(4) bases: vec4<u32>, @location(5) color: vec4<f32>,
    @location(6) light: vec4<u32>, @location(7) snow: u32) -> HorizonWeatherOut {
    let phase = horizon_entity_weather_phase(animation, bases, snow,
        horizon_entity_weather_time.values);
    let v = horizon_entity_entity_vertex(position, uv + phase, 0u, color, light, vec4(0.0));
    var out: HorizonWeatherOut;
    out.clip = v.clip;
    out.uv = v.uv;
    out.color = v.color;
    out.rect = rect;
    // entity_vertex's light: block in y, sky in x, 0..240.
    out.light = min(vec2(f32(light.y), f32(light.x)) / 240.0, vec2(1.0));
    out.position = position;
    out.snow = snow;
    return out;
}
@fragment fn horizon_weather_fs(in: HorizonWeatherOut) -> @location(0) vec4<f32> {
    let texel = horizon_entity_weather_texel(in.uv, in.rect,
        textureDimensions(horizon_entity_atlas));
    let color = textureLoad(horizon_entity_atlas, texel, 0) * in.color;
    if color.a < 0.1 { discard; }
    let input = WeatherInput(vec4(horizon_line_in(color.rgb), color.a), in.light, in.position,
        in.snow != 0u);
    let out = weather(input);
    return vec4(horizon_line_out(out.rgb), out.a);
}
";

/// The shader of a native pack's weather stage `source`.
fn native_source(source: &str, linear: bool) -> String {
    format!(
        "{source}\n// Horizon's weather (entity.wgsl)\n{}{}{NATIVE_ENTRIES}",
        super::wgsl_prefix::prefixed(&super::entity_shader(), "horizon_entity_"),
        super::native_post::line_helpers(linear)
    )
}

/// A native pack's weather pipeline: its `stage` (with the option values `constants`), then
/// entity.wgsl with every name prefixed, then the entries above. Group 0 is the entities',
/// 1 the fall clock (`time_layout`), 3 the pack's frame.
pub(super) fn native_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    entities: &wgpu::BindGroupLayout,
    time_layout: &wgpu::BindGroupLayout,
    frame: &super::native_post::NativeFrame,
    stage: &horizon_shader_api::check::CheckedStage,
    constants: &[(String, f64)],
) -> Result<wgpu::RenderPipeline, String> {
    use horizon_shader_api::stages::GROUP;
    let text = native_source(&stage.source, frame.linear);
    let module = naga::front::wgsl::parse_str(&text)
        .map_err(|e| format!("{}: {}", stage.file, e.emit_to_string(&text)))?;
    let present = super::native_post::present_constants(&module, constants);
    let mut groups: [Option<&wgpu::BindGroupLayout>; GROUP as usize + 1] = Default::default();
    groups[0] = Some(entities);
    groups[1] = Some(time_layout);
    groups[GROUP as usize] = Some(&frame.layout);
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Native shader pack weather"),
        bind_group_layouts: &groups,
        ..Default::default()
    });
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(&super::dx12_compiler::module_label(&stage.label)),
        source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(module)),
    });
    let options = wgpu::PipelineCompilationOptions {
        constants: &present,
        ..Default::default()
    };
    let attributes = wgpu::vertex_attr_array![0=>Float32x3,1=>Float32x2,2=>Float32x4,
        3=>Float32x4,4=>Uint32x4,5=>Unorm8x4,6=>Uint8x4,7=>Uint32];
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Native shader pack weather"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("horizon_weather_vs"),
            compilation_options: options.clone(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Vertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &attributes,
            })],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: Some(depth_stencil()),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("horizon_weather_fs"),
            compilation_options: options,
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState {
                    color: wgpu::BlendState::ALPHA_BLENDING.color,
                    // The frame's alpha stays as the surfaces left it.
                    alpha: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::Zero,
                        dst_factor: wgpu::BlendFactor::One,
                        operation: wgpu::BlendOperation::Add,
                    },
                }),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });
    let internal = pollster::block_on(internal.pop());
    if let Some(e) = internal.or(pollster::block_on(validation.pop())) {
        return Err(format!("{}: {e}", stage.file));
    }
    Ok(pipeline)
}

#[cfg(test)]
mod tests {
    use super::native_source;

    #[test]
    fn a_native_weather_stage_validates() {
        use horizon_shader_api::stages::StageKind;
        let source = StageKind::Weather.prelude()
            + "fn weather(input: WeatherInput) -> vec4<f32> {\n    \
               return input.color * vec4(input.light, input.position.x, f32(input.snow));\n}\n";
        let text = native_source(&source, false);
        let module = naga::front::wgsl::parse_str(&text)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&text)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&text)));
    }

    #[test]
    fn weather_writes_no_depth() {
        let depth = super::depth_stencil();
        assert_eq!(depth.depth_write_enabled, Some(false));
        assert_eq!(
            depth.depth_compare,
            Some(wgpu::CompareFunction::GreaterEqual)
        );
    }

    #[repr(C)]
    #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
    struct Case {
        animation: [f32; 4],
        bases: [u32; 4],
        time: [f32; 4],
        uv: [f32; 2],
        snow: u32,
        _pad: u32,
    }
}
