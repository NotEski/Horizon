use super::*;
use crate::chunk::Light;

#[test]
fn padded_steps_match_coordinate_lookup_through_the_border() {
    // Coordinate lookup is the old addressing path, independent of step_index
    // and the direction table. Include every cell and the full two-cell halo.
    let neighbors = [
        (Direction::Down, [0, -1, 0]),
        (Direction::Up, [0, 1, 0]),
        (Direction::North, [0, 0, -1]),
        (Direction::South, [0, 0, 1]),
        (Direction::West, [-1, 0, 0]),
        (Direction::East, [1, 0, 0]),
    ];
    for y in 0..16 {
        for z in 0..16 {
            for x in 0..16 {
                let cell = (pi(0, y, z) + x as usize) as isize;
                assert_eq!(cell as usize, pi(x, y, z));
                for (face, [dx, dy, dz]) in neighbors {
                    assert_eq!(
                        (cell + OFFSETS[face as usize]) as usize,
                        pi(x + dx, y + dy, z + dz)
                    );
                }
                for dy in -2..=2 {
                    for dz in -2..=2 {
                        for dx in -2..=2 {
                            assert_eq!(
                                (cell + step_index([dx, dy, dz])) as usize,
                                pi(x + dx, y + dy, z + dz)
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn padded_reuse_resets_missing_neighbors_and_matches_chunk_reads_across_layouts() {
    let mut pad = Padded::default();
    let mut own = Box::new([u32::MAX; 4096]);
    for min_y in [MIN_Y, -256, 0, 256] {
        let layout = crate::chunk::ColumnLayout::new(min_y, 32).unwrap();
        let base_y = min_y + 16;
        let mut center = Chunk::with_layout(0, 0, layout);
        center.set(0, base_y, 0, 7);
        center.set(15, base_y + 15, 15, 9);
        let mut neighbor = Chunk::with_layout(1, 0, layout);
        neighbor.set(0, base_y + 2, 3, 11);
        let mut region = [[None; 3]; 3];
        region[1][1] = Some(&center);
        region[1][2] = Some(&neighbor);
        pad.fill(&region, 1, &mut own);
        let buffers = (pad.blocks.as_ptr(), pad.light.as_ptr());
        for current in [region, [[None; 3]; 3], region] {
            pad.fill(&current, 1, &mut own);
            for y in -B..16 + B {
                for z in -B..16 + B {
                    for x in -B..16 + B {
                        let chunk = current[((z + 16) >> 4) as usize][((x + 16) >> 4) as usize];
                        // A missing neighbour continues the centre's edge column.
                        let (block, light) = match (chunk, current[1][1]) {
                            (Some(c), _) => (
                                c.get(x & 15, base_y + y, z & 15),
                                c.light(x & 15, base_y + y, z & 15),
                            ),
                            (None, Some(c)) => {
                                let (ex, ez) = (x.clamp(0, 15), z.clamp(0, 15));
                                (c.get(ex, base_y + y, ez), c.light(ex, base_y + y, ez))
                            }
                            (None, None) => (0, 0xF0),
                        };
                        assert_eq!(pad.blocks[pi(x, y, z)], block);
                        assert_eq!(pad.light[pi(x, y, z)], light);
                    }
                }
            }
            assert_eq!(buffers, (pad.blocks.as_ptr(), pad.light.as_ptr()));
        }
    }
}

#[test]
fn padded_fill_reads_every_neighbour_and_its_light_like_chunk_reads() {
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut pad = Padded::default();
    let mut own = Box::new([0; 4096]);
    for min_y in [MIN_Y, 0] {
        let layout = crate::chunk::ColumnLayout::new(min_y, 32 * 16).unwrap();
        // Nine chunks with their own blocks and per-block light, near the
        // bottom and top sections too, where the padding leaves the column.
        let chunks: Vec<Chunk> = (0..9)
            .map(|i| {
                let mut c = Chunk::with_layout(i % 3 - 1, i / 3 - 1, layout);
                for s in [0, 1, 30, 31] {
                    for _ in 0..300 {
                        let (x, y, z) = (next() % 16, next() % 16, next() % 16);
                        let y = min_y + s * 16 + y as i32;
                        c.set(x as i32, y, z as i32, 1 + (next() % 40) as u32);
                    }
                    let mut light = Box::new([0u8; 4096]);
                    light.iter_mut().for_each(|l| *l = next() as u8);
                    std::sync::Arc::make_mut(&mut c.sections[s as usize]).light =
                        Light::Full(light);
                }
                c
            })
            .collect();
        let region: [[Option<&Chunk>; 3]; 3] =
            std::array::from_fn(|rz| std::array::from_fn(|rx| Some(&chunks[rz * 3 + rx])));
        for sy in [0, 1, 30, 31] {
            pad.fill(&region, sy, &mut own);
            let base_y = min_y + sy * 16;
            for y in -B..16 + B {
                for z in -B..16 + B {
                    for x in -B..16 + B {
                        let c = region[((z + 16) >> 4) as usize][((x + 16) >> 4) as usize].unwrap();
                        let (cx, cy, cz) = (x & 15, base_y + y, z & 15);
                        assert_eq!(
                            pad.blocks[pi(x, y, z)],
                            c.get(cx, cy, cz),
                            "{min_y} {sy} {x} {y} {z}"
                        );
                        assert_eq!(
                            pad.light[pi(x, y, z)],
                            c.light(cx, cy, cz),
                            "{min_y} {sy} {x} {y} {z}"
                        );
                    }
                }
            }
        }
    }
}
