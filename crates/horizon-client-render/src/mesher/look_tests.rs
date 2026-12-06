//! The quads' looks (`QuadLook`, a shader pack's `tint`, `shade`, `ao` and `face`) through the
//! real mesher: each quad's look gives back its vertex colour, they stay with their quads
//! through the solid sort and a mesh without them is the same; and `emission`, which the vertex
//! holds, is the block's light level. Needs prepared resources, like the other mesher geometry
//! tests.
use super::opaque_ice_tests::{Fixture, fixture};
use super::*;
use crate::chunk::Chunk;

fn mesh_in(f: &Fixture, chunk: &Chunk, looks: bool, nether: bool) -> SectionMesh {
    mesh_for(f, chunk, (looks, nether, false))
}

/// `mesh_in`, and whether a `shaders/` pack draws the terrain (`Mesher::shader_pack`).
fn mesh_for(
    f: &Fixture,
    chunk: &Chunk,
    (looks, nether, shader_pack): (bool, bool, bool),
) -> SectionMesh {
    let region = [[Some(chunk); 3]; 3];
    let mut mesher = Mesher {
        nether_shading: nether,
        shader_pack_lighting: false,
        separate_ao: false,
        shader_pack,
        looks,
        assets: &f.assets,
        render: &f.render,
        tables: &f.tables,
        biomes: &f.biomes,
        visibility: f.visibility.clone(),
        zoom: BiomeZoom::new(0),
        blend_radius: 0,
        smooth_lighting: true,
        cutout_leaves: true,
        opaque_ice: false,
        translucent_layers: &[],
        leaf_culling: LeafCullingMode::Off,
        hidden_states: &[],
        part_tables: Default::default(),
    };
    let mut mesh = mesher.mesh(&region, 0);
    mesh.sort_solid();
    mesh
}

fn state(f: &Fixture, name: &str, properties: &[(&str, &str)]) -> u32 {
    let registry = f.assets.registry;
    let mut state = registry
        .state(registry.default_state(name).unwrap())
        .unwrap()
        .clone();
    for (key, value) in properties {
        state.properties.insert((*key).into(), (*value).into());
    }
    registry.id(&state).unwrap().0
}

const BASE: i32 = MIN_Y + 4;

fn quads(mesh: &SectionMesh) -> impl Iterator<Item = (&[TerrainVertex; 4], QuadLook)> {
    let solid = mesh.solid.as_chunks::<4>().0.iter().zip(&mesh.solid_looks);
    let translucent = mesh.translucent.as_chunks::<4>().0.iter();
    solid
        .chain(translucent.zip(&mesh.translucent_looks))
        .map(|(q, &l)| (q, l))
}

/// `shade` is the shade the mesher gave the quad, not one of its normal: a torch's element
/// takes the top's shade on every face (`shade_direction_override`), a lantern's body is
/// shaded by face and its handle as the top, and a comparator holds both kinds and a torch
/// shaded by face. In the Nether the top's shade is 0.9.
#[test]
#[ignore = "daily"]
fn shade_is_the_shade_the_quad_was_given() {
    let f = fixture();
    let blocks = [
        ("minecraft:torch", &[][..]),
        ("minecraft:lantern", &[]),
        ("minecraft:comparator", &[("powered", "true")]),
    ];
    let mut chunk = Chunk::empty(0, 0);
    for (i, (name, properties)) in blocks.iter().enumerate() {
        chunk.set(1 + 4 * i as i32, BASE, 1, state(&f, name, properties));
    }
    for nether in [false, true] {
        let mesh = mesh_in(&f, &chunk, true, nether);
        let top = if nether { 0.9 } else { 1.0 };
        // The shades of each block's quads by the face they look toward: up, the sides.
        let shades = |i: usize| -> Vec<(u32, f32)> {
            let x = (1 + 4 * i) as f32;
            quads(&mesh)
                .filter(|(q, _)| q.iter().all(|v| (x - 0.01..x + 1.01).contains(&v.pos[0])))
                .map(|(_, l)| (l.0[0] >> 27 & 7, SHADES[(l.0[0] >> 24 & 7) as usize - 1]))
                .collect()
        };
        let torch = shades(0);
        assert!(
            torch.len() >= 5 && torch.iter().all(|&(_, s)| s == top),
            "{torch:?}"
        );
        for i in [1, 2] {
            let quads = shades(i);
            let sides = |s: f32| quads.iter().any(|&(face, shade)| face >= 2 && shade == s);
            // Shaded by face (north and south 0.8, west and east 0.6), and as the top.
            assert!(
                sides(0.8) && sides(0.6) && sides(top),
                "{}: {quads:?}",
                blocks[i].0
            );
        }
    }
}
