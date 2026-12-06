#[path = "../../src/gfx/sunrise_fan.rs"]
mod sunrise_fan;

#[path = "../../src/gfx/wgsl_prefix.rs"]
mod wgsl_prefix;

fn sunrise_shader() -> String {
    let terrain = include_str!("../../src/terrain.wgsl");
    let start = terrain.find("fn sunrise_weight_full").unwrap();
    let end = terrain[start..].find("// The sky's colour").unwrap() + start;
    let mut source = String::from(
        "struct Globals { sunrise: vec4<f32>, sunrise_fan: array<vec4<f32>,32> }\n\
         @group(0) @binding(0) var<uniform> globals: Globals;\n\
         @group(0) @binding(1) var<storage,read> rays: array<vec4<f32>>;\n\
         @group(0) @binding(2) var<storage,read_write> results: array<vec2<f32>>;\n",
    );
    source.push_str(&terrain[start..end]);
    source.push_str(
        "@compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id: vec3<u32>) {\n\
             if id.x < arrayLength(&rays) {\n\
                 let d = rays[id.x].xyz;\n\
                 results[id.x] = vec2(sunrise_weight_full(d), sunrise_weight(d));\n\
             }\n\
         }\n",
    );
    source
}

#[test]
fn extracted_sunrise_shader_validates() {
    let module = naga::front::wgsl::parse_str(&sunrise_shader()).unwrap();
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap();
}

#[test]
fn native_pack_sky_keeps_sunrise_helpers_private() {
    use wgsl_prefix::{TERRAIN, prefixed, section};
    // Use the same shared helper, complete terrain sections and prefixer as native_sky.rs.
    let sky = prefixed(
        &[
            wgsl_prefix::HDR_LIGHT,
            section(TERRAIN, "struct Globals {", "@group(0) @binding(1)"),
            section(TERRAIN, "fn linear_fog(", "fn apply_fog("),
            section(TERRAIN, "struct SkyOut {", "// rendertype_lines"),
        ]
        .concat(),
        "horizon_sky_",
    );
    for name in [
        "sunrise_weight",
        "sunrise_weight_full",
        "sunrise_triangle_weight",
    ] {
        assert!(sky.contains(&format!("fn horizon_sky_{name}(")));
    }
    // A native pack may declare the same helper names as the renderer.
    let own = "fn sunrise_weight(d: vec3<f32>) -> f32 { return d.x; }\n\
               fn sunrise_weight_full(d: vec3<f32>) -> f32 { return d.y; }\n\
               fn sunrise_triangle_weight(d: vec3<f32>, i: u32) -> f32 { return d.z + f32(i); }\n";
    let module = naga::front::wgsl::parse_str(&format!("{own}\n{sky}")).unwrap();
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap();
}

#[test]
fn complete_terrain_shader_still_validates_for_fallback_sky() {
    let module =
        naga::front::wgsl::parse_str(&(wgsl_prefix::HDR_LIGHT.to_owned() + wgsl_prefix::TERRAIN))
            .unwrap();
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap();
}
