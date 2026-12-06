use super::*;
use std::cell::Cell;

// Frozen pre-cache generator: compare every Vertex byte, including primitive
// order and the original camera-relative rounding, without game resources.
fn reference(seed: i64, at: [f64; 3], camera: DVec3, uv: [f32; 2]) -> Vec<Vertex> {
    let mut out = Vec::new();
    // ARGB 0.45, 0.45, 0.5 at 0.3 alpha, packed RGBA.
    let color = (76u32 << 24) | (127 << 16) | (114 << 8) | 114;
    let b = Bolt { seed, at };
    {
        let o = (glam::DVec3::from_array(b.at) - camera).as_vec3();
        let mut random = LegacyRandom::new(b.seed);
        let (mut xs, mut zs) = ([0f32; 8], [0f32; 8]);
        let (mut x_off, mut z_off) = (0f32, 0f32);
        for i in (0..8).rev() {
            xs[i] = x_off;
            zs[i] = z_off;
            x_off += (random.next_int_bound(11).unwrap_or(5) - 5) as f32;
            z_off += (random.next_int_bound(11).unwrap_or(5) - 5) as f32;
        }
        for layer in 0..4 {
            let mut random = LegacyRandom::new(b.seed);
            for branch in 0..3 {
                let trunk = branch == 0;
                let start = 7 - branch;
                let end = if trunk { 0 } else { start - 3 + 1 };
                let mut sx = xs[start] - x_off;
                let mut sz = zs[start] - z_off;
                for segment in (end..=start).rev() {
                    let (ex, ez) = (sx, sz);
                    let spread = if trunk { 11 } else { 31 };
                    sx += (random.next_int_bound(spread).unwrap_or(0) - spread / 2) as f32;
                    sz += (random.next_int_bound(spread).unwrap_or(0) - spread / 2) as f32;
                    let mut top = 0.1 + layer as f32 * 0.2;
                    let mut bottom = top;
                    if trunk {
                        top *= segment as f32 * 0.1 + 1.0;
                        bottom *= (segment as f32 - 1.0) * 0.1 + 1.0;
                    }
                    for (rx, rz, lx, lz) in [
                        (false, false, true, false),
                        (true, false, true, true),
                        (true, true, false, true),
                        (false, true, false, false),
                    ] {
                        let s = |p: bool, r: f32| if p { r } else { -r };
                        let y0 = segment as f32 * 16.0;
                        let corners = [
                            [sx + s(rx, bottom), y0, sz + s(rz, bottom)],
                            [ex + s(rx, top), y0 + 16.0, ez + s(rz, top)],
                            [ex + s(lx, top), y0 + 16.0, ez + s(lz, top)],
                            [sx + s(lx, bottom), y0, sz + s(lz, bottom)],
                        ];
                        for c in corners {
                            out.push(Vertex {
                                normal: [0; 4],
                                pos: (o + glam::Vec3::from_array(c)).to_array(),
                                uv,
                                // The HDR tier lightning.rs adds; the geometry is vanilla's.
                                layer: 2 | u32::from(crate::mesher::VERY_BRIGHT) << 16,
                                color,
                                light: 240 | 240 << 8,

                                glint_uv: [0.0, 0.0],
                            });
                        }
                    }
                }
            }
        }
    }
    out
}

fn seeds() -> Vec<i64> {
    let mut seeds = vec![0, 1, -1, i64::MIN, i64::MAX, 0x123456789abcdef];
    let mut random = LegacyRandom::new(42);
    seeds.extend((0..256).map(|_| random.next_long()));
    seeds
}

/// Pinned 26.3 LightningBoltRenderer.lambda$submit$0, captured with an
/// identity PoseStack and a VertexConsumer recording big-endian xyz floats.
#[test]
fn geometry_matches_pinned_vanilla_vertex_digest() {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    for seed in seeds() {
        for vertex in geometry(seed, [0.0; 2]) {
            for value in vertex.pos {
                digest.update(value.to_be_bytes());
            }
        }
    }
    assert_eq!(
        format!("{:x}", digest.finalize()),
        "a9ed25caa50b9aa340faa4bb417b3d533b061f0dce66514e4bb212931444dee6"
    );
}

#[test]
fn retained_geometry_matches_original_generator() {
    let uv = [0.8125, 0.03125];
    for seed in seeds() {
        let local = geometry(seed, uv);
        assert_eq!(local.len(), QUADS as usize * 4);
        for (at, camera) in [
            ([0.0; 3], DVec3::ZERO),
            ([12.5, 64.0, -12.5], DVec3::new(-4.25, 71.125, 32.5)),
            (
                [29_999_999.5, -64.0, -29_999_999.5],
                DVec3::new(29_999_987.125, 67.75, -29_999_983.875),
            ),
        ] {
            let offset = offset(&Bolt { seed, at }, camera);
            let translated: Vec<_> = local
                .iter()
                .map(|v| Vertex {
                    pos: (glam::Vec3::from_array(offset) + glam::Vec3::from_array(v.pos))
                        .to_array(),
                    ..*v
                })
                .collect();
            let expected = reference(seed, at, camera, uv);
            assert_eq!(
                bytemuck::cast_slice::<_, u8>(&translated),
                bytemuck::cast_slice::<_, u8>(&expected),
                "seed {seed}"
            );
        }
    }
}

#[test]
fn cache_tracks_seed_lifecycle_movement_and_atlas_reload() {
    let mut cache = Cache::new();
    let builds = Cell::new(0);
    let build = |seed, uv| {
        builds.set(builds.get() + 1);
        geometry(seed, uv)
    };
    let mut bolts = [
        Bolt {
            seed: 123,
            at: [0.0; 3],
        },
        Bolt {
            seed: 456,
            at: [1.0; 3],
        },
    ];
    fn input(bolts: &[Bolt]) -> Input<'_> {
        Input {
            bolts,
            uv: [0.25, 0.5],
        }
    }
    cache.prepare(&input(&bolts), build);
    assert_eq!(builds.get(), 2);
    assert_eq!(cache.meshes.len(), 2);
    // Any number of rendered frames or multiplayer position updates reuse meshes.
    for i in 0..100 {
        bolts[0].at = [i as f64; 3];
        cache.prepare(&input(&bolts), build);
    }
    assert_eq!(builds.get(), 2);
    // A flash changes the seed; retire its previous mesh immediately.
    bolts[0].seed = 789;
    cache.prepare(&input(&bolts), build);
    assert_eq!(builds.get(), 3);
    assert!(!cache.meshes.contains_key(&123));
    // Removal retains other bolts, and repeated seeds still share geometry.
    bolts[0].seed = 456;
    cache.prepare(&input(&bolts), build);
    assert_eq!(builds.get(), 3);
    assert_eq!(cache.meshes.len(), 1);
    // Atlas replacement must update white texel UVs without changing the seed.
    cache.prepare(
        &Input {
            bolts: &bolts,
            uv: [0.75, 0.25],
        },
        build,
    );
    assert_eq!(builds.get(), 4);
    assert_eq!(cache.meshes[&456].mesh[0].uv, [0.75, 0.25]);
    // Disconnect/dimension switch/expiry drops every retained resource.
    cache.prepare(&Input::default(), build);
    assert!(cache.meshes.is_empty());
    assert_eq!(cache.meshes.capacity(), 0);
    cache.prepare(&input(&bolts), build);
    assert_eq!(builds.get(), 5);
}

#[test]
fn long_flash_sequence_keeps_only_active_seeds() {
    let mut cache = Cache::new();
    for seed in 0..10_000 {
        cache.prepare(
            &Input {
                bolts: &[Bolt { seed, at: [0.0; 3] }],
                uv: [0.0; 2],
            },
            |seed, _| seed,
        );
        assert_eq!(cache.meshes.len(), 1);
        assert_eq!(cache.meshes[&seed].mesh, seed);
        assert!(cache.meshes.capacity() < 16);
    }
}

/// `horizon/white` (4x4 texels) at (40, 12) of a 64x32 atlas.
const ATLAS: (u32, u32) = (64, 32);
fn white_sprite() -> crate::hud::Rect {
    let (w, h) = (ATLAS.0 as f32, ATLAS.1 as f32);
    crate::hud::Rect {
        u0: 40.0 / w,
        v0: 12.0 / h,
        u1: 44.0 / w,
        v1: 16.0 / h,
        w: 4,
        h: 4,
    }
}

/// The white sprite's corner is on its border with the next atlas texels,
/// which nearest sampling picks for most of a bolt's fragments (#3171): the
/// point sampled is at least a texel inside the sprite.
#[test]
fn white_uv_is_inside_the_white_sprite() {
    let [u, v] = white_uv(&white_sprite());
    let (x, y) = (u * ATLAS.0 as f32, v * ATLAS.1 as f32);
    assert!((41.0..=43.0).contains(&x), "u at texel {x}");
    assert!((13.0..=15.0).contains(&y), "v at texel {y}");
}
