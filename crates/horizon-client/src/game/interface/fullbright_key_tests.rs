//! `key.fullbright` (#18700): Horizon's fullbright switch has a rebindable key of its own, and
//! the key does nothing where another server's world holds the extra off.
use crate::game::{Game, Screen, game_tests::tests::server_game};

/// A game at play whose fullbright key is F7, its settings saved into a scratch folder (the
/// key's press saves them, as the Video settings' switch does).
fn with_playing_game(test: impl FnOnce(&mut Game<'_>, &std::path::Path)) {
    let scratch =
        std::env::temp_dir().join(format!("horizon-fullbright-key-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    if horizon_client::logging::player_dir_override().is_none() {
        horizon_client::logging::set_player_dir(scratch.clone());
    }
    let mut resources = None;
    let mut game = server_game(&mut resources);
    game.screen = Screen::Playing;
    game.settings.keys.set("key.fullbright", "key.keyboard.f7");
    test(&mut game, &horizon_client::logging::player_dir());
    let _ = std::fs::remove_dir_all(&scratch);
}

/// `key.fullbright` bound to a mouse button on Controls (#18700): the button's press is the same
/// toggle the key's is, its release presses nothing, and the button's other mappings still run.
#[test]
#[ignore = "daily"]
fn a_mouse_bound_fullbright_press_toggles_the_extra_and_keeps_the_buttons_mappings() {
    use winit::event::{DeviceId, ElementState, MouseButton, WindowEvent};
    use winit::event_loop::ControlFlow;
    use winit::keyboard::KeyCode;

    struct Loop;
    impl crate::game::event_loop::EventLoopCtl for Loop {
        fn exit(&self) {}
        fn set_control_flow(&self, _: ControlFlow) {}
    }

    with_playing_game(|game, dir| {
        game.settings.keys.set("key.fullbright", "key.mouse.7");
        // The same button drives a vanilla mapping too: the press is the button's, not the key's.
        game.settings.keys.set("key.forward", "key.mouse.7");
        // In play the pointer is already grabbed; the first press only grabs it.
        game.captured = true;
        let mouse = |state| WindowEvent::MouseInput {
            device_id: DeviceId::dummy(),
            state,
            button: MouseButton::Other(6),
        };

        game.handle_window_event_inner(&Loop, mouse(ElementState::Pressed));
        assert!(
            game.settings.extras.fullbright,
            "the press toggles the extra"
        );
        assert!(game.fullbright());
        let extras = std::fs::read_to_string(dir.join(horizon_client::extras::FILE)).unwrap();
        assert!(extras.contains("fullbright:true"), "{extras}");
        assert!(
            game.keys.raw(&KeyCode::KeyW),
            "the button's other mapping still ran"
        );

        // A release is not a press: the extra stays as it is.
        game.handle_window_event_inner(&Loop, mouse(ElementState::Released));
        assert!(game.settings.extras.fullbright, "a release toggled it");
        assert!(!game.keys.raw(&KeyCode::KeyW));

        // A button the player did not bind to it is not this one's.
        game.handle_window_event_inner(
            &Loop,
            WindowEvent::MouseInput {
                device_id: DeviceId::dummy(),
                state: ElementState::Pressed,
                button: MouseButton::Other(5),
            },
        );
        assert!(
            game.settings.extras.fullbright,
            "an unbound button toggled it"
        );
    });
}
