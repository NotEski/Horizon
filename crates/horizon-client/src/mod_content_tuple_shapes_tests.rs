use super::*;

#[test]
fn tuple_shapes_follow_final_state_order_and_separate_collision() {
    let declaration = r#"{"template":"minecraft:test","item":false,
      "state_properties":{"active":{"type":"boolean"}},
      "shapes":{"properties":["axis","active"],
        "values":{"x,true":[[0,0,0,0.5,1,1]]},"default":[[0,0,0,1,1,1]]},
      "collision_shapes":{"properties":["active","axis"],
        "values":{"true,x":[[0,0,0,0.25,1,1]]},"default":[]}}"#;
    let (base, mods) = block_base("tuple-shapes", &[declaration]);
    let plan = Plan::new(&base, &mods).unwrap();
    let block = &plan.blocks[0];
    let shapes = block.shapes.as_ref().unwrap();
    let collisions = block.collision_shapes.as_ref().unwrap();
    assert_eq!(shapes.len(), 4);
    assert_eq!(collisions.len(), 4);
    for (index, (template, combo)) in block.state_combinations().enumerate() {
        let special = template == 0
            && combo
                .iter()
                .any(|(name, value)| name == "active" && value == "true");
        assert_eq!(
            shapes[index].bounds().unwrap().max(Axis::X),
            if special { 0.5 } else { 1.0 }
        );
        assert_eq!(collisions[index].is_empty(), !special);
        if special {
            assert_eq!(collisions[index].bounds().unwrap().max(Axis::X), 0.25);
        }
    }
    let mut gameplay: J =
        serde_json::from_slice(&fs::read(base.join("gameplay-facts.json")).unwrap()).unwrap();
    plan.json("gameplay-facts.json", &mut gameplay).unwrap();
    let Some(J::Arr(rows)) = gameplay.get("states") else {
        panic!("states")
    };
    for (index, row) in rows[2..].iter().enumerate() {
        assert_eq!(row.get("full_collision"), Some(&J::Bool(false)));
        let Some(J::Arr(outline)) = row.get("outline") else {
            panic!("outline")
        };
        assert_eq!(outline.len(), shapes[index].boxes().len());
    }
    let mut tag = Tag::Compound(Compound::from([
        (
            JavaString::from("states"),
            Tag::List(vec![test_state_row("x"), test_state_row("y")]),
        ),
        (JavaString::from("shapes"), Tag::List(Vec::new())),
        (
            JavaString::from("cached_shapes"),
            Tag::IntArray(vec![-1, -1]),
        ),
    ]));
    plan.nbt(&mut tag);
    plan.declared_shapes(&mut tag, true).unwrap();
    let Some(Tag::List(entries)) = tag.get("shapes") else {
        panic!("shapes")
    };
    let Some(Tag::IntArray(mapping)) = tag.get("cached_shapes") else {
        panic!("mapping")
    };
    for (index, shape) in collisions.iter().enumerate() {
        assert_eq!(entries[mapping[2 + index] as usize], encode_shape(shape));
    }
    fs::remove_dir_all(base.parent().unwrap()).unwrap();
}

/// Mods give vanilla states entity-context shapes (`vanilla_block_shapes`): a clip cuts
/// each state's own vanilla outline, a table selects by the vanilla properties, and the mod
/// whose id sorts first keeps a block's class in a channel. The shapes reach the collision
/// table as context rows of the vanilla states.
#[test]
fn vanilla_block_shapes_reach_vanilla_states_and_the_first_mod_keeps_a_claim() {
    let (base, _) = block_base_of(
        "vanilla-block-shapes",
        &[],
        r#"{"states":[
      ["minecraft:air",false,false,"",{"id":"minecraft:air"}],
      ["minecraft:test",false,false,"",{"id":"minecraft:test","properties":{"axis":"x"}}],
      ["minecraft:test",false,false,"",{"id":"minecraft:test","properties":{"axis":"y"}}]],
      "defaults":{"minecraft:air":0,"minecraft:test":1}}"#,
    );
    let post = r#"{"item":"minecraft:test","outline":[[0.25,0,0.25,0.75,1.5,0.75]]}"#;
    fs::write(
        base.join("gameplay-facts.json"),
        format!(r#"{{"states":[{{"item":"minecraft:air","outline":[]}},{post},{post}]}}"#),
    )
    .unwrap();
    let scratch = base.parent().unwrap().to_owned();
    let declare = |id: &str, json: &str| {
        let (toml, path) = (
            manifest(id, ""),
            format!("data/{id}/horizon/vanilla_block_shapes/posts.json"),
        );
        folder_mod(
            &scratch.join(id),
            &[("horizon-mod.toml", &toml), (&path, json)],
        )
    };
    let alpha = declare(
        "alpha",
        r#"{"blocks":["minecraft:test"],
        "outline_context_shapes":{"player":{"clip":[0,0,0,1,1,1]}},
        "collision_context_shapes":{"player":{"properties":["axis"],
          "values":{"x":[[0,0,0,1,0.5,1]]},"default":[]}}}"#,
    );
    let beta = declare(
        "beta",
        r#"{"blocks":["minecraft:test"],
        "collision_context_shapes":{"player":{"default":[[0,0,0,1,1,1]]},"item":{"default":[]}}}"#,
    );
    // Given out of order: the ids decide.
    let mods = [beta, alpha];
    let plan = Plan::new(&base, &mods).unwrap();
    assert_eq!(plan.warnings.len(), 1, "{:?}", plan.warnings);
    assert!(
        plan.warnings[0].starts_with("mod beta: the collision of minecraft:test for player")
            && plan.warnings[0].contains("mod alpha's"),
        "{:?}",
        plan.warnings
    );
    assert!(!plan.vanilla_contexts.contains_key(&0));
    let (x, y) = (&plan.vanilla_contexts[&1], &plan.vanilla_contexts[&2]);
    for row in [x, y] {
        let outline = row["outline_player"].bounds().unwrap();
        assert_eq!((outline.min(Axis::X), outline.max(Axis::Y)), (0.25, 1.0));
        assert!(
            row["collision_item"].is_empty(),
            "beta keeps the item class"
        );
    }
    assert_eq!(x["collision_player"].bounds().unwrap().max(Axis::Y), 0.5);
    assert!(y["collision_player"].is_empty());
    let mut tag = Tag::Compound(Compound::from([
        (JavaString::from("shapes"), Tag::List(Vec::new())),
        (
            JavaString::from("cached_shapes"),
            Tag::IntArray(vec![-1, -1, -1]),
        ),
    ]));
    plan.declared_shapes(&mut tag, true).unwrap();
    let Some(Tag::List(rows)) = tag.get("context_shapes") else {
        panic!("context rows")
    };
    assert_eq!(
        rows.iter().map(|row| row.get("state")).collect::<Vec<_>>(),
        [Some(&Tag::Int(1)), Some(&Tag::Int(2))]
    );
    let Some(Tag::List(entries)) = tag.get("shapes") else {
        panic!("shapes")
    };
    let Some(Tag::Int(id)) = rows[0].get("collision_player") else {
        panic!("collision_player")
    };
    assert_eq!(entries[*id as usize], encode_shape(&x["collision_player"]));
    fs::remove_dir_all(scratch).unwrap();
}

/// Declared outline shapes feed gameplay lighting and both occlusion tables,
/// independently of the optional collision shape.
#[test]
fn declared_shapes_drive_lighting_and_occlusion() {
    for (label, no_occlusion) in [("occluding", false), ("nonoccluding", true)] {
        let declaration = format!(
            r#"{{"template":"minecraft:test","item":false,
          "properties":{{"occludes":{}}},
          "shapes":{{"properties":["axis"],"values":{{"x":[[0,0,0,1,1,1]],"y":[[0,0,0,0.5,1,1]]}}}},
          "collision_shapes":{{"default":[]}}}}"#,
            !no_occlusion
        );
        let (base, mods) = block_base(label, &[&declaration]);
        let plan = Plan::new(&base, &mods).unwrap();
        let row =
            r#"{"can_occlude":true,"solid_render":true,"dampening":15,"skylight_down":false}"#;
        let mut gameplay: J =
            serde_json::from_str(&format!(r#"{{"states":[{row},{row}]}}"#)).unwrap();
        plan.json("gameplay-facts.json", &mut gameplay).unwrap();
        let Some(J::Arr(rows)) = gameplay.get("states") else {
            panic!("states")
        };
        let full = &rows[2];
        let partial = &rows[3];
        assert_eq!(full.get("solid_render"), Some(&J::Bool(!no_occlusion)));
        assert_eq!(
            full.get("dampening"),
            Some(&J::Num((if no_occlusion { 1 } else { 15 }).into()))
        );
        assert_eq!(partial.get("solid_render"), Some(&J::Bool(false)));
        assert_eq!(full.get("shape_occlusion"), Some(&J::Bool(false)));
        assert_eq!(
            partial.get("shape_occlusion"),
            Some(&J::Bool(!no_occlusion))
        );
        assert_eq!(partial.get("skylight_down"), Some(&J::Bool(true)));
        assert_eq!(partial.get("dampening"), Some(&J::Num(0.into())));
        let mut shapes = Tag::Compound(Compound::from([
            (
                JavaString::from("states"),
                Tag::List(vec![test_state_row("x"), test_state_row("y")]),
            ),
            (JavaString::from("shapes"), Tag::List(Vec::new())),
            (
                JavaString::from("cached_shapes"),
                Tag::IntArray(vec![-1, -1]),
            ),
        ]));
        plan.nbt(&mut shapes);
        plan.declared_shapes(&mut shapes, false).unwrap();
        let Some(Tag::List(entries)) = shapes.get("shapes") else {
            panic!("shapes")
        };
        let Some(Tag::IntArray(indices)) = shapes.get("cached_shapes") else {
            panic!("indices")
        };
        let expected = plan.blocks[0].shapes.as_ref().unwrap();
        for (index, shape) in expected.iter().enumerate() {
            assert_eq!(entries[indices[2 + index] as usize], encode_shape(shape));
        }
        fs::remove_dir_all(base.parent().unwrap()).unwrap();
    }
}

#[test]
fn declared_partial_shapes_observe_waterlogging_and_template_light_overrides() {
    let declaration = r#"{"template":"minecraft:test","item":false,
      "shapes":{"default":[[0,0,0,1,0.5,1]]}}"#;
    let facts = r#"{"states":[
      ["minecraft:test",false,false,"",{"id":"minecraft:test","properties":{"waterlogged":"false"}}],
      ["minecraft:test",false,true,"",{"id":"minecraft:test","properties":{"waterlogged":"true"}}]],
      "defaults":{"minecraft:test":0}}"#;
    let (base, mods) = block_base_of("shape-light-water", &[declaration], facts);
    let plan = Plan::new(&base, &mods).unwrap();
    let row = r#"{"can_occlude":true,"solid_render":true,"dampening":15,"skylight_down":false}"#;
    let mut gameplay: J = serde_json::from_str(&format!(r#"{{"states":[{row},{row}]}}"#)).unwrap();
    plan.json("gameplay-facts.json", &mut gameplay).unwrap();
    let Some(J::Arr(rows)) = gameplay.get("states") else {
        panic!("states")
    };
    assert_eq!(rows[2].get("skylight_down"), Some(&J::Bool(true)));
    assert_eq!(rows[2].get("dampening"), Some(&J::Num(0.into())));
    assert_eq!(rows[3].get("skylight_down"), Some(&J::Bool(false)));
    assert_eq!(rows[3].get("dampening"), Some(&J::Num(1.into())));
    drop(plan);
    fs::write(base.join("block-behaviours.json"), r#"{"blocks":[{"name":"minecraft:test","class":["TintedGlassBlock","TransparentBlock","Block"]}]}"#).unwrap();
    let plan = Plan::new(&base, &mods).unwrap();
    let mut gameplay: J = serde_json::from_str(&format!(r#"{{"states":[{row},{row}]}}"#)).unwrap();
    plan.json("gameplay-facts.json", &mut gameplay).unwrap();
    let Some(J::Arr(rows)) = gameplay.get("states") else {
        panic!("states")
    };
    assert_eq!(rows[2].get("skylight_down"), Some(&J::Bool(false)));
    assert_eq!(rows[2].get("dampening"), Some(&J::Num(15.into())));
    fs::remove_dir_all(base.parent().unwrap()).unwrap();
}

#[test]
fn collision_only_preserves_outline_and_shape_typos_are_errors() {
    let declaration = r#"{"template":"minecraft:test","collision_shapes":{"default":[]}}"#;
    let (base, mods) = block_base("collision-only", &[declaration]);
    let plan = Plan::new(&base, &mods).unwrap();
    assert!(plan.blocks[0].shapes.is_none());
    assert!(
        plan.blocks[0]
            .collision_shapes
            .as_ref()
            .unwrap()
            .iter()
            .all(VoxelShape::is_empty)
    );
    let mut gameplay: J =
        serde_json::from_str(r#"{"states":[{"outline":[[0,0,0,1,1,1]]},{"outline":[]}]}"#).unwrap();
    plan.json("gameplay-facts.json", &mut gameplay).unwrap();
    let Some(J::Arr(rows)) = gameplay.get("states") else {
        panic!("states")
    };
    assert_eq!(rows[0].get("outline"), rows[2].get("outline"));
    assert_eq!(rows[1].get("outline"), rows[3].get("outline"));
    assert_eq!(rows[2].get("full_collision"), Some(&J::Bool(false)));
    fs::remove_dir_all(base.parent().unwrap()).unwrap();
    for (index, table) in [
        r#"{"properties":["axis","typo"],"default":[]}"#,
        r#"{"properties":["axis"],"values":{"bad":[]},"default":[]}"#,
        r#"{"properties":["axis"],"values":{"x":[]}}"#,
    ]
    .iter()
    .enumerate()
    {
        let declaration = format!(r#"{{"template":"minecraft:test","collision_shapes":{table}}}"#);
        let (base, mods) = block_base(&format!("collision-typo-{index}"), &[&declaration]);
        assert!(Plan::new(&base, &mods).is_err(), "{table}");
        fs::remove_dir_all(base.parent().unwrap()).unwrap();
    }
}
