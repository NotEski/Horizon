//! Original synthetic geometry visibility controls; no pack shader code or assets.
use glam::Mat4;

fn frame<'a>(
    hud: &'a crate::hud::HudBatch,
    celestial: &'a [super::super::Vertex],
) -> super::super::Frame<'a> {
    super::super::Frame {
        camera: Default::default(),
        yaw: Default::default(),
        pitch: Default::default(),
        fov_degrees: Default::default(),
        eye: Default::default(),
        eye_rotation: Default::default(),
        first_person: Default::default(),
        bob: Mat4::IDENTITY,
        spin: Mat4::IDENTITY,
        sky: Default::default(),
        shadow_scene_revision: Default::default(),
        shadow_cache: Default::default(),
        distance: Default::default(),
        detail_distance: 128.0,
        depth_far: 1024.0,
        underwater: Default::default(),
        water_plane: Default::default(),
        cave_culling: Default::default(),
        title: Default::default(),
        gui_only: false,
        sky_blocked: Default::default(),
        skybox: true,
        end_sky: Default::default(),
        end_sky_sprite: Default::default(),
        boss_world_fog: Default::default(),
        environment_fog: Default::default(),
        water_fog: Default::default(),
        fog: Default::default(),
        dark_disc: Default::default(),
        outline: Default::default(),
        outline_after_terrain: Default::default(),
        outline_high_contrast: Default::default(),
        pvp: Default::default(),
        debug_lines: Default::default(),
        debug_lines_on_top: Default::default(),
        debug_crosshair: Default::default(),
        hud,
        glint_alpha: Default::default(),
        glint_ticks: Default::default(),
        nether_lighting: Default::default(),
        entities: Default::default(),
        static_block_entities: Default::default(),
        visible_static_block_entity_sections: Default::default(),
        static_block_entity_stats: Default::default(),
        entity_motion: Default::default(),
        entity_motion_posed: Default::default(),
        glowing: Default::default(),
        entity_spans: Default::default(),
        skin: Default::default(),
        weather: Default::default(),
        weather_time: crate::weather::Time::new(0, 0.0),
        dynamic_lights: Default::default(),
        colored_lights: Default::default(),
        emissive_layers: Default::default(),
        clouds: Default::default(),
        lightning: Default::default(),
        additive: Default::default(),
        see_through: Default::default(),
        world_primitives: Default::default(),
        shadow_only: Default::default(),
        celestial,
        stars: Default::default(),
        hand: Default::default(),
        hand_items: Default::default(),
        hand_fov_degrees: Default::default(),
        screen: Default::default(),
        pack: Default::default(),
        border: Default::default(),
        game_time: Default::default(),
        shader_game_time: Default::default(),
        end_portal_sprites: Default::default(),
        crumbling_sprite: Default::default(),
        ticks: Default::default(),
        darkness: Default::default(),
        night_vision: Default::default(),
        block_flicker: Default::default(),
        boss_darken: Default::default(),
        menu_blur: Default::default(),
        chunk_fade: Default::default(),
        post_effects: crate::post_chain::Request {
            effects: &[],
            root: crate::post_chain::Request::none().root,
            menu_blur_radius: 0.0,
            globals: Default::default(),
            extras: None,
        },
    }
}

#[test]
fn pack_visibility_selects_geometry_without_changing_order_or_unrelated_parts() {
    let hud = crate::hud::HudBatch::new(
        [8, 1],
        crate::hud::GuiScale {
            requested: 0,
            unicode: false,
        },
    );
    let mut frame = frame(&hud, &[]);
    frame.sky.sunrise_color[3] = 1.0;
    frame.stars = Some((Mat4::IDENTITY, 1.0));
    frame.dark_disc = true;
    for mask in 0u8..16 {
        let visibility = horizon_shaders::SkyVisibility {
            sky: mask & 1 != 0,
            stars: mask & 2 != 0,
            sun: mask & 4 != 0,
            moon: mask & 8 != 0,
        };
        let selected = super::super::pack_sky::parts(
            [20..30, 30..40, 40..50, 50..60, 60..70],
            &frame,
            2,
            visibility,
        );
        let mut expected = Vec::new();
        if mask & 1 != 0 {
            expected.push(("SKY", false, 20..30));
        }
        if mask & 1 != 0 {
            expected.push(("SUNSET", false, 30..40));
        }
        if mask & 4 != 0 {
            expected.push(("SUN", true, 0..6));
        }
        if mask & 8 != 0 {
            expected.push(("MOON", true, 6..12));
        }
        if mask & 2 != 0 {
            expected.push(("STARS", false, 40..50));
        }
        if mask & 1 != 0 {
            expected.push(("VOID", false, 50..60));
        }
        assert_eq!(
            selected
                .into_iter()
                .map(|p| (p.stage, p.textured, p.range))
                .collect::<Vec<_>>(),
            expected,
            "mask={mask}"
        );
        frame.end_sky = true;
        frame.boss_world_fog = true;
        let fan = super::super::pack_sky::parts(
            [20..30, 30..40, 40..50, 50..60, 60..70],
            &frame,
            2,
            visibility,
        );
        assert_eq!(fan.len(), 1);
        assert_eq!(fan[0].stage, "SKY");
        assert_eq!(fan[0].range, 60..70);
        frame.end_sky = false;
        frame.boss_world_fog = false;
    }
    frame.sky.sunrise_color[3] = 0.0;
    frame.stars = None;
    frame.dark_disc = false;
    let parts = super::super::pack_sky::parts(
        [20..30, 30..40, 40..50, 50..60, 60..70],
        &frame,
        0,
        Default::default(),
    );
    assert_eq!(
        parts.into_iter().map(|p| p.stage).collect::<Vec<_>>(),
        ["SKY"]
    );
}

#[test]
fn a_pack_switch_and_a_pack_sky_each_hide_their_own_body() {
    use super::super::pack_visibility::visible_bodies;
    use crate::mesher::{LOW, VERY_BRIGHT, Vertex};
    let quad = |tier: u8| {
        let mut v: Vertex = bytemuck::Zeroable::zeroed();
        v.layer = 2 | u32::from(tier) << 16;
        [v; 4]
    };
    // The sun's quad first, the moon's last (`Game::celestial_geometry`).
    let sun_and_moon = [quad(VERY_BRIGHT), quad(LOW)].concat();
    let switches = |sun, moon| horizon_shaders::SkyVisibility {
        sun,
        moon,
        ..Default::default()
    };
    let drawn =
        |own: (bool, bool), visibility| visible_bodies(&sun_and_moon, false, own, visibility);
    // Nothing hides anything.
    assert_eq!(drawn((false, false), switches(true, true)), 0..12);
    // The switch hides one body, the pack's own sky the other.
    assert!(drawn((true, false), switches(true, false)).is_empty());
    assert!(drawn((false, true), switches(false, true)).is_empty());
    // Each alone leaves the other.
    assert_eq!(drawn((true, false), switches(true, true)), 6..12);
    assert_eq!(drawn((false, true), switches(true, true)), 0..6);
    assert_eq!(drawn((false, false), switches(false, true)), 6..12);
    assert_eq!(drawn((false, false), switches(true, false)), 0..6);
    // The End's flashes are neither a sun nor a moon: they keep their whole range.
    let flashes = [quad(VERY_BRIGHT), quad(VERY_BRIGHT)].concat();
    assert_eq!(
        visible_bodies(&flashes, true, (true, true), switches(false, false)),
        0..12
    );
    assert!(visible_bodies(&[], false, (false, false), switches(true, true)).is_empty());
}
