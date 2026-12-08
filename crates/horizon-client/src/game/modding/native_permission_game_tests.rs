//! Permission nodes against a real server world: `operator_level` for online and offline players,
//! and `player_hide_node` with the answers the game keeps per viewer.

use super::native_guest_turn_tests::with_guests;
use horizon_client::server::user_lists::{
    BanList, IpBanList, NameAndId, OpEntry, OpList, WhiteList,
};
use mod_api::{NodeDefault, PermissionLevel, PermissionNode, PermissionValueType};
use std::sync::{Arc, Mutex};

fn set_level(game: &mut super::Game<'_>, conn: u32, level: u8) {
    let host = game.lan.as_mut().unwrap();
    host.hub
        .update_guest(conn, |guest| guest.permission = level)
        .unwrap();
}

/// A dedicated server's operator list, in the scratch folder `dir`, naming `uuid` at `level`.
fn ops_listing(
    dir: &std::path::Path,
    uuid: u128,
    level: i32,
) -> Arc<Mutex<crate::game::dedicated::Lists>> {
    let mut ops = OpList::new(dir.join("ops.json"));
    ops.add(OpEntry {
        user: NameAndId {
            id: uuid,
            name: "Dana".to_owned(),
        },
        level,
        bypasses_player_limit: false,
    });
    Arc::new(Mutex::new(crate::game::dedicated::Lists {
        ops,
        white: WhiteList::new(dir.join("whitelist.json")),
        bans: BanList::new(dir.join("banned-players.json")),
        ip_bans: IpBanList::new(dir.join("banned-ips.json")),
        use_whitelist: false,
        enforce_whitelist: false,
        op_level: 4,
        player_idle_timeout: 0,
        stop: false,
        autosave: true,
        whitelist_bypass: Vec::new(),
    }))
}

#[test]
#[ignore = "daily"]
fn operator_level_reads_online_players_live_and_offline_ones_from_the_operator_lists() {
    with_guests(|game| {
        set_level(game, 13, 2);
        assert_eq!(game.operator_level(13), Some(2));
        // Offline: the world's operators (a LAN or single-player server)...
        game.lan.as_mut().unwrap().hub.ops.insert(0xb0b, 3);
        assert_eq!(game.operator_level(0xb0b), Some(3));
        // ...and a dedicated server's ops.json.
        let scratch = tempfile::tempdir().unwrap();
        game.server_lists = Some(ops_listing(scratch.path(), 0xd0d, 4));
        assert_eq!(game.operator_level(0xd0d), Some(4));
        // A UUID no list names is level 0.
        assert_eq!(game.operator_level(0xca401), Some(0));
    });
}

#[test]
#[ignore = "daily"]
fn a_node_hidden_player_is_seen_by_whom_the_node_grants_until_a_resend_asks_again() {
    with_guests(|game| {
        let node = PermissionNode::new("staff.see", PermissionValueType::Boolean);
        let levels = game.permission_query_state.level_source(|_| None);
        game.permission_service.set_level_source(levels);
        game.permission_service
            .register_node(node.clone(), NodeDefault::Level(PermissionLevel::Admins))
            .unwrap();
        game.permission_service.finish_gathering(None);
        set_level(game, 13, 3);
        let (hidden, viewer) = (game.player(12).unwrap(), game.player(13).unwrap());
        assert!(game.player_hide_node(hidden, Some(&node)));
        assert_eq!(game.player_sees(viewer, hidden), Ok(true));
        // Below the node's level now, the viewer keeps its answer until its tree is resent.
        set_level(game, 13, 0);
        assert_eq!(game.player_sees(viewer, hidden), Ok(true));
        game.player_resend_command_tree(viewer).unwrap();
        assert_eq!(game.player_sees(viewer, hidden), Ok(false));
        // Shown again to everyone.
        assert!(game.player_hide_node(hidden, None));
        assert_eq!(game.player_sees(viewer, hidden), Ok(true));
        let integer = PermissionNode::new("staff.see", PermissionValueType::Integer);
        assert!(!game.player_hide_node(hidden, Some(&integer)));
    });
}

#[test]
#[ignore = "daily"]
fn showing_a_node_hide_again_leaves_a_plain_level_hide_alone() {
    with_guests(|game| {
        let (hidden, viewer) = (game.player(12).unwrap(), game.player(13).unwrap());
        set_level(game, 13, 0);
        assert!(game.player_hide(hidden, Some(3)));
        assert_eq!(game.player_sees(viewer, hidden), Ok(false));
        assert!(game.player_hide_node(hidden, None));
        assert_eq!(game.player_sees(viewer, hidden), Ok(false));
    });
}

#[test]
#[ignore = "daily"]
fn the_world_owner_has_a_level_and_an_offline_world_op_is_granted_by_it() {
    with_guests(|game| {
        let owner = 0x0dd_u128;
        game.level.player_uuid = Some(horizon_client::lan::playerdata::uuid_ints(owner));
        game.set_allow_commands(true);
        assert_eq!(game.operator_level(owner), Some(4));
        game.set_allow_commands(false);
        assert_eq!(game.operator_level(owner), Some(0));

        // The built-in handler answers an offline LAN op at level 3 a level-2 node.
        let node = PermissionNode::new("a.staff", PermissionValueType::Boolean);
        let levels = game.permission_query_state.level_source(|_| None);
        game.permission_service.set_level_source(levels);
        game.permission_service
            .register_node(
                node.clone(),
                NodeDefault::Level(PermissionLevel::Gamemasters),
            )
            .unwrap();
        game.permission_service.finish_gathering(None);
        game.lan.as_mut().unwrap().hub.ops.insert(0xb0b, 3);
        assert_eq!(
            game.permission_query(&node, 0xb0b, &[]),
            Ok(mod_api::PermissionValue::Boolean(true))
        );
        assert_eq!(
            game.permission_query(&node, 0xca401, &[]),
            Ok(mod_api::PermissionValue::Boolean(false))
        );
        // The owner with commands allowed is granted it too.
        game.set_allow_commands(true);
        assert_eq!(
            game.permission_query(&node, owner, &[]),
            Ok(mod_api::PermissionValue::Boolean(true))
        );
    });
}
