//! The SDK: every template and the example pack pass the check, and the
//! `horizon-shader` tool makes, checks and packages a pack.
use horizon_shader_api::{Pack, check};
use std::path::Path;

#[test]
fn the_example_pack_passes() {
    let dir = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/packs/golden_hour"));
    let report = check(&Pack::read(dir).unwrap()).unwrap();
    let labels: Vec<_> = report.stages.iter().map(|s| s.label.as_str()).collect();
    assert_eq!(labels, ["Warm horizon", "Glow", "Colour grade"]);
}

/// Horizon's HDR look as a pack: its shared source is the look file, the one the renderer's own
/// shaders start with (`horizon-client-render`'s `gfx/wgsl_prefix.rs` reads it from this folder).
/// It reads the light sources' fields and the full-light lightmap, and `lit_tint` rather than the
/// terrain's looks.
#[test]
fn the_look_pack_passes() {
    let dir = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/packs/horizon_hdr"));
    let pack = Pack::read(dir).unwrap();
    assert_eq!(pack.manifest.shared, ["hdr_look.wgsl"]);
    let report = check(&pack).unwrap();
    let labels: Vec<_> = report.stages.iter().map(|s| s.label.as_str()).collect();
    assert_eq!(labels, ["Blocks", "Tone curve", "Entities"]);
    let material = &report.stages[0];
    assert!(material.light_source() && material.lit_tint() && !material.reads_looks());
    assert!(report.stages[2].light_source());
}

#[test]
fn the_traced_examples_pass_without_the_scene_and_with_it() {
    for (pack, label) in [
        ("traced_shadows", "Sun shadows"),
        ("traced_water", "Reflecting water"),
        ("traced_lights", "Block lights"),
    ] {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("packs")
            .join(pack);
        let report = check(&Pack::read(&dir).unwrap()).unwrap();
        assert!(report.manifest.ray_tracing.is_some());
        let labels: Vec<_> = report.stages.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(labels, [label]);
        assert!(report.stages[0].scene.is_some(), "{pack}");
    }
}
