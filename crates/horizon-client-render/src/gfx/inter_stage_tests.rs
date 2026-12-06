//! Every render pipeline's stage interface against the weakest GPUs' limit (#8195).
//!
//! OpenGL 3.3 drivers (a GeForce 9100M G) allow `max_inter_stage_shader_variables` = 15, and wgpu
//! counts the fragment stage's built-in inputs (`front_facing`, `sample_index`, ...) against it.
//! A pipeline over that limit panics at start-up on such a GPU, with no way to run the game, so
//! this checks the shaders with naga, without a GPU.

/// `Limits::downlevel_defaults().max_inter_stage_shader_variables`, the least a GPU offers.
pub(in crate::gfx) const LIMIT: u32 = 15;

/// One entry point's variables: the user-defined `@location`s and the built-ins wgpu counts.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::gfx) struct Interface {
    pub(in crate::gfx) entry: String,
    /// Vertex outputs or fragment inputs, user-defined.
    user: u32,
    /// The fragment stage's `front_facing`, `sample_index`, `sample_mask` and `primitive_index`
    /// inputs, which wgpu counts as one variable each; 0 for a vertex stage.
    built_ins: u32,
}

impl Interface {
    pub(in crate::gfx) fn total(&self) -> u32 {
        self.user + self.built_ins
    }
}

/// The bindings an argument or a result carries, a struct's members flattened.
fn bindings(
    module: &naga::Module,
    binding: &Option<naga::Binding>,
    ty: naga::Handle<naga::Type>,
) -> Vec<naga::Binding> {
    if let Some(binding) = binding {
        return vec![binding.clone()];
    }
    match &module.types[ty].inner {
        naga::TypeInner::Struct { members, .. } => {
            members.iter().filter_map(|m| m.binding.clone()).collect()
        }
        _ => Vec::new(),
    }
}

fn is_location(binding: &naga::Binding) -> bool {
    matches!(binding, naga::Binding::Location { .. })
}

/// The stage interface of every vertex and fragment entry point of `source`.
pub(in crate::gfx) fn interfaces(source: &str) -> Vec<Interface> {
    let module = naga::front::wgsl::parse_str(source).unwrap();
    let mut out = Vec::new();
    for entry in &module.entry_points {
        let function = &entry.function;
        let (user, built_ins) = match entry.stage {
            naga::ShaderStage::Vertex => {
                let outputs: Vec<_> = function
                    .result
                    .iter()
                    .flat_map(|r| bindings(&module, &r.binding, r.ty))
                    .collect();
                (outputs.iter().filter(|b| is_location(b)).count(), 0)
            }
            naga::ShaderStage::Mesh => {
                let outputs = entry
                    .mesh_info
                    .as_ref()
                    .map(|info| bindings(&module, &None, info.vertex_output_type))
                    .unwrap_or_default();
                (outputs.iter().filter(|b| is_location(b)).count(), 0)
            }
            naga::ShaderStage::Fragment => {
                let inputs: Vec<_> = function
                    .arguments
                    .iter()
                    .flat_map(|a| bindings(&module, &a.binding, a.ty))
                    .collect();
                let built_ins = inputs
                    .iter()
                    .filter(|b| {
                        matches!(
                            b,
                            naga::Binding::BuiltIn(
                                naga::BuiltIn::FrontFacing
                                    | naga::BuiltIn::SampleIndex
                                    | naga::BuiltIn::SampleMask
                                    | naga::BuiltIn::PrimitiveIndex
                            )
                        )
                    })
                    .count();
                (inputs.iter().filter(|b| is_location(b)).count(), built_ins)
            }
            _ => continue,
        };
        out.push(Interface {
            entry: entry.name.clone(),
            user: user as u32,
            built_ins: built_ins as u32,
        });
    }
    out
}

/// The audit counts what wgpu counts (the failure of #8195: 15 user-defined + `FrontFacing`).
#[test]
fn a_front_facing_input_counts_against_the_limit() {
    let source = "struct Io { @builtin(position) p: vec4<f32>, @location(0) a: vec4<f32>, @location(1) b: f32 }
        @vertex fn vs() -> Io { return Io(vec4<f32>(0.0), vec4<f32>(0.0), 0.0); }
        @fragment fn fs(in: Io, @builtin(front_facing) f: bool) -> @location(0) vec4<f32> { return in.a; }";
    assert_eq!(
        interfaces(source),
        vec![
            Interface {
                entry: "vs".into(),
                user: 2,
                built_ins: 0
            },
            Interface {
                entry: "fs".into(),
                user: 2,
                built_ins: 1
            },
        ]
    );
}
