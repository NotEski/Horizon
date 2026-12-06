//! The one-biome shortcut of `Tints::get` against the full blend. Needs the
//! prepared biome data, like the other mesher tests that load resources.
use super::*;

/// A chunk whose every quart cell holds `biome`.
fn filled(cx: i32, cz: i32, biome: u16) -> Chunk {
    let mut chunk = Chunk::empty(cx, cz);
    for qy in 0..(384 / 4) {
        for qz in 0..4 {
            for qx in 0..4 {
                chunk.set_biome_cell(qx, qy, qz, biome);
            }
        }
    }
    chunk
}

/// A pack root holding `files` (path, bytes), for colormap tests.
fn pack(files: &[(&str, Vec<u8>)]) -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "horizon-mesher-colormap-{}-{n}",
        std::process::id()
    ));
    for (path, bytes) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    root
}

/// A one-row PNG of RGBA pixels.
fn png_row(pixels: &[[u8; 4]]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, pixels.len() as u32, 1);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&pixels.concat()).unwrap();
    writer.finish().unwrap();
    out
}

#[test]
fn a_polytone_colormap_tints_by_biome_and_keeps_the_biome_colour_where_transparent() {
    let biomes = Biomes::from_jsons(&[
        (
            "minecraft:plains",
            serde_json::json!({"effects": {"water_color": 0x3F76E4}}),
        ),
        (
            "minecraft:desert",
            serde_json::json!({"effects": {"water_color": 0x32A598}}),
        ),
    ]);
    // Left to right: transparent, red. Desert maps to column 1, plains (unnamed) to column 0.
    let root = pack(&[
        (
            "assets/mypack/polytone/colormaps/water.png",
            png_row(&[[0, 0, 0, 0], [255, 0, 0, 255]]),
        ),
        (
            "assets/mypack/polytone/colormaps/water.json",
            br#"{"x_axis": "biome_id", "y_axis": 0, "biome_id_mapper": {"minecraft:desert": 1, "texture_size": 2}}"#
                .to_vec(),
        ),
    ]);
    let colormaps = vec![Arc::new(
        crate::environment::Colormap::load(
            &horizon_assets::resource_source::ResourceSource::directory(root.clone()),
            "mypack:water",
        )
        .unwrap(),
    )];
    for (biome, expected) in [(1, 0xFF_0000), (0, 0x3F_76E4)] {
        let chunks: Vec<Vec<Chunk>> = (0..3)
            .map(|rz| (0..3).map(|rx| filled(rx - 1, rz - 1, biome)).collect())
            .collect();
        let region: [[Option<&Chunk>; 3]; 3] =
            std::array::from_fn(|rz| std::array::from_fn(|rx| Some(&chunks[rz][rx])));
        let mut tints = Tints::new(&region, &biomes, BiomeZoom::new(0), 0, [0, 0, 64]);
        tints.colormaps = &colormaps;
        tints.water_colormap = Some(0);
        assert_eq!(tints.water(3, 4, 5), expected, "biome {biome}");
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_biome_colormap_blends_over_a_biome_edge_as_the_vanilla_water_tint_does() {
    let (plains_water, desert_water) = (0x3F_76E4, 0x32_A598);
    let biomes = Biomes::from_jsons(&[
        (
            "minecraft:plains",
            serde_json::json!({"effects": {"water_color": plains_water}}),
        ),
        (
            "minecraft:desert",
            serde_json::json!({"effects": {"water_color": desert_water}}),
        ),
    ]);
    let rgba = |c: u32| [(c >> 16) as u8, (c >> 8) as u8, c as u8, 255];
    // Each biome's column holds its own water colour, so the blended map must give vanilla's
    // blended water tint (ClientLevel.calculateBlockTint) everywhere.
    let colormap = |blend: &str| {
        let json = format!(
            r#"{{"x_axis": "biome_id", "y_axis": 0, {blend}
                "biome_id_mapper": {{"minecraft:desert": 1, "texture_size": 2}}}}"#
        );
        let root = pack(&[
            (
                "assets/mypack/polytone/colormaps/water.png",
                png_row(&[rgba(plains_water), rgba(desert_water)]),
            ),
            (
                "assets/mypack/polytone/colormaps/water.json",
                json.into_bytes(),
            ),
        ]);
        let map = crate::environment::Colormap::load(
            &crate::resource_source::ResourceSource::directory(root.clone()),
            "mypack:water",
        )
        .unwrap();
        std::fs::remove_dir_all(root).unwrap();
        vec![Arc::new(map)]
    };
    let (desert, plains) = (biomes.id("minecraft:desert"), biomes.id("minecraft:plains"));
    // The west neighbours are desert, the section and the rest plains: an edge at x = 0.
    let chunks: Vec<Vec<Chunk>> = (0..3)
        .map(|rz| {
            (0..3)
                .map(|rx| filled(rx - 1, rz - 1, if rx == 0 { desert } else { plains }))
                .collect()
        })
        .collect();
    let region: [[Option<&Chunk>; 3]; 3] =
        std::array::from_fn(|rz| std::array::from_fn(|rx| Some(&chunks[rz][rx])));
    let blended = colormap("");
    let unblended = colormap(r#""biome_blend": false,"#);
    let mut edge_differs = false;
    for radius in [1, 3] {
        let tints = || {
            let mut t = Tints::new(&region, &biomes, BiomeZoom::new(7), radius, [0, 0, 64]);
            t.water_colormap = Some(0);
            t
        };
        let (mut map, mut plain, mut vanilla) = (tints(), tints(), tints());
        map.colormaps = &blended;
        plain.colormaps = &unblended;
        vanilla.water_colormap = None;
        for z in 0..16 {
            for x in 0..16 {
                let expected = vanilla.water(x, 4, z);
                assert_eq!(map.water(x, 4, z), expected, "r{radius} at {x} {z}");
                edge_differs |= plain.water(x, 4, z) != expected;
            }
        }
    }
    assert!(edge_differs, "the square must cross the edge somewhere");
}

#[test]
fn biome_colors_and_a_grass_block_colormap_replace_their_whole_biome_function() {
    let biomes = Biomes::from_jsons(&[(
        "minecraft:plains",
        serde_json::json!({"effects": {"water_color": 0x3F76E4}}),
    )]);
    // biome_colors gives water a flat green; a block modifier colours oak leaves with a map,
    // which Polytone spreads to the whole foliage function.
    let root = pack(&[
        (
            "assets/mypack/polytone/colors.json",
            br#"{"biome_colors": {"water": "0x00ff00"}}"#.to_vec(),
        ),
        (
            "assets/mypack/polytone/colormaps/leaves.png",
            png_row(&[[0, 0, 255, 255]]),
        ),
        (
            "assets/mypack/polytone/block_modifiers/oak.json",
            br#"{"targets": ["minecraft:oak_leaves"], "colormap": "mypack:leaves"}"#.to_vec(),
        ),
    ]);
    let modifiers = crate::environment::polytone_colormap_modifiers(
        &horizon_assets::resource_source::ResourceSource::directory(root.clone()),
    );
    let functions = biome_functions(
        &horizon_assets::resource_source::ResourceSource::directory(root.clone()),
        &modifiers,
    );
    let tints: Vec<_> = functions.iter().map(|(t, _)| *t).collect();
    assert_eq!(tints.len(), 2);
    assert!(tints[0] == [Tint::Foliage] && tints[1] == [Tint::Water]);
    let colormaps: Vec<_> = functions.into_iter().map(|(_, c)| Arc::new(c)).collect();
    let chunks: Vec<Vec<Chunk>> = (0..3)
        .map(|rz| (0..3).map(|rx| filled(rx - 1, rz - 1, 0)).collect())
        .collect();
    let region: [[Option<&Chunk>; 3]; 3] =
        std::array::from_fn(|rz| std::array::from_fn(|rx| Some(&chunks[rz][rx])));
    let mut tints = Tints::new(&region, &biomes, BiomeZoom::new(0), 0, [0, 0, 64]);
    tints.colormaps = &colormaps;
    tints.water_colormap = Some(1);
    assert_eq!(tints.water(3, 4, 5), 0x00_FF00);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn only_a_colormap_that_ignores_the_height_is_shared_up_a_column() {
    let root = pack(&[
        (
            "assets/mypack/polytone/colormaps/flat.png",
            png_row(&[[1, 2, 3, 255]]),
        ),
        (
            "assets/mypack/polytone/colormaps/flat.json",
            br#"{"x_axis": "biome_id", "y_axis": "r.noise(o.x/60, o.z/60)"}"#.to_vec(),
        ),
        (
            "assets/mypack/polytone/colormaps/tall.png",
            png_row(&[[1, 2, 3, 255]]),
        ),
        (
            "assets/mypack/polytone/colormaps/tall.json",
            br#"{"y_axis": "y_level"}"#.to_vec(),
        ),
    ]);
    let load = |id| {
        crate::environment::Colormap::load(
            &horizon_assets::resource_source::ResourceSource::directory(root.clone()),
            id,
        )
        .unwrap()
    };
    assert!(load("mypack:flat").column);
    assert!(!load("mypack:tall").column);
    std::fs::remove_dir_all(root).unwrap();
}
