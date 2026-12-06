use super::*;

#[test]
#[ignore = "daily"]
fn vanilla_biome_palettes_are_byte_identical_after_reload() {
    let root = PathBuf::from(std::env::var_os("HORIZON_TEST_RESOURCES").expect("resources"));
    let assets = crate::assets::Assets::load(&root).expect("assets");
    let biomes = Biomes::load(&horizon_assets::resource_source::ResourceRoot::directory(
        root,
    ))
    .expect("biomes");
    let mut chunk = Chunk::empty(0, 0);
    for i in 0..64 {
        chunk.set_biome_cell(
            i % 4,
            20 + i / 16,
            (i / 4) % 4,
            biomes.id(if i % 2 == 0 {
                "minecraft:forest"
            } else {
                "minecraft:plains"
            }),
        );
    }
    let saved = encode(&chunk, assets.registry, &biomes);
    let loaded = decode(&saved, assets.registry, &biomes).expect("chunk");
    let resaved = encode(&loaded, assets.registry, &biomes);
    let palettes = |root: &NamedTag| {
        let Some(Tag::List(sections)) = root.tag.get("sections") else {
            panic!("sections")
        };
        sections
            .iter()
            .map(|section| {
                let tag = NamedTag {
                    name: "".into(),
                    tag: section.get("biomes").expect("biomes").clone(),
                };
                horizon_core::nbt::write_named(&tag, horizon_core::nbt::Limits::default())
                    .expect("NBT")
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(palettes(&saved), palettes(&resaved));
}
