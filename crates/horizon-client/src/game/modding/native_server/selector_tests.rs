//! Acceptance tests through the registered native command dispatcher and real server selectors.

use super::*;



#[test]
fn selector_kinds_publish_vanilla_flags_and_share_parser_suggestions() {
    let commands = [
        mod_api::Command::new("one <target:entity>"),
        mod_api::Command::new("many <target:entities>"),
        mod_api::Command::new("person <target:player>"),
        mod_api::Command::new("people <target:players>"),
    ];
    let (tree, _, problems) = command_tree(&commands, |_| false, &HashMap::new());
    assert!(problems.is_empty(), "{problems:?}");
    let mut dispatcher = Dispatcher::new();
    register_dispatcher(
        &mut dispatcher,
        &tree,
        "native_mod_command",
        &HashMap::new(),
    );
    let mut registries = horizon_client::command::Registries {
        permission: 4,
        players: vec!["Alice".into(), "Bob".into()],
        selected_entities: vec!["00000000-0000-0000-0000-000000000007".into()],
        ..Default::default()
    };
    for (name, amount, kind, single, players) in [
        ("one", "single", "entities", true, false),
        ("many", "multiple", "entities", false, false),
        ("person", "single", "players", true, true),
        ("people", "multiple", "players", false, true),
    ] {
        let node = &tree["children"][name]["children"]["target"];
        assert_eq!(node["parser"], "minecraft:entity");
        assert_eq!(node["properties"], json!({"amount": amount, "type": kind}));
        let root = dispatcher.nodes[0]
            .children
            .iter()
            .copied()
            .find(|id| {
                matches!(&dispatcher.nodes[*id].kind,
                horizon_client::command::NodeKind::Literal(literal) if literal == name)
            })
            .unwrap();
        let argument = dispatcher.nodes[root].children[0];
        assert!(matches!(&dispatcher.nodes[argument].kind,
            horizon_client::command::NodeKind::Argument {
                ty: ArgType::Entity { single: s, players: p }, ..
            } if *s == single && *p == players));
        for (prefix, expected) in [("Al", "Alice"), ("@", "@a")] {
            let input = format!("{name} {prefix}");
            let parsed = dispatcher.parse(&input, &registries);
            let (_, suggestions) = dispatcher.suggestions(&parsed, input.len(), &registries);
            assert!(
                suggestions
                    .iter()
                    .any(|suggestion| suggestion.text == expected),
                "{input}: {suggestions:?}"
            );
        }
        let input = format!("{name} 000");
        let parsed = dispatcher.parse(&input, &registries);
        let (_, suggestions) = dispatcher.suggestions(&parsed, input.len(), &registries);
        assert_eq!(
            suggestions
                .iter()
                .any(|suggestion| suggestion.text == "00000000-0000-0000-0000-000000000007"),
            !players
        );
        registries.permission = 0;
        let input = format!("{name} @");
        let parsed = dispatcher.parse(&input, &registries);
        let (_, suggestions) = dispatcher.suggestions(&parsed, input.len(), &registries);
        assert!(
            !suggestions
                .iter()
                .any(|suggestion| suggestion.text.starts_with('@'))
        );
        registries.permission = 4;
    }
}

