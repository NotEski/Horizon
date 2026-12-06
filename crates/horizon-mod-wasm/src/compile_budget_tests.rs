//! Actual subprocess compilation, not a sleep or mocked compiler.
use std::path::Path;

#[test]
fn compiler_worker() {
    let Some(input) = std::env::var_os("HORIZON_TEST_COMPILE_INPUT") else {
        return;
    };
    crate::compile_child::compile(
        Path::new(&input),
        &std::env::var("HORIZON_TEST_COMPILE_KEY").unwrap(),
    )
    .unwrap();
}

#[test]
fn installed_settings_refusal_worker() {
    let Some(root) = std::env::var_os("HORIZON_TEST_SETTINGS_ROOT") else {
        return;
    };
    let root = Path::new(&root);
    let dedicated = std::env::var("HORIZON_TEST_SETTINGS_SIDE").unwrap() == "server";
    let value = std::env::var("HORIZON_TEST_SETTINGS_VALUE").unwrap();
    let player = root.join("player");
    let mut args = vec!["--game-dir".to_owned(), "game".to_owned()];
    if dedicated {
        args.push("--dedicated".to_owned());
        args.push("nogui".to_owned());
    } else {
        args.push("--player-dir".to_owned());
        args.push(player.to_str().unwrap().to_owned());
    }
    let launch =
        horizon_mod_package::selection::LaunchArguments::parse(args.into_iter(), root, root, None)
            .unwrap();
    let loaded = crate::load_installed(&launch, &player);
    let expected =
        crate::Refusal::CompileSetting(crate::compile_budget::SettingError::InvalidValue(value));
    assert!(loaded.mods.is_empty());
    assert_eq!(loaded.refused, [("example".to_owned(), expected.clone())]);
    // These are the public registry consumed by the Mods page and startup content exclusion.
    assert_eq!(crate::refused(), loaded.refused);
    assert_eq!(crate::refusal("example"), Some(expected.clone()));
    assert_eq!(crate::refusal("unrelated"), None);
    crate::initialize(&[]);
    assert_eq!(crate::refusal("example"), Some(expected));
}
