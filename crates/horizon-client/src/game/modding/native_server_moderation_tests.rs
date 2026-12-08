//! A dedicated server's mods taking vanilla roots over (`replace_vanilla_commands`), the ban lists
//! they write (`ban_player`, `ban_ip`...) and the ban screen they answer (`player_login_refused`),
//! against real LAN guests.

use super::native_guest_turn_tests::with_guests;
use horizon_client::text::Text;
use horizon_server_files::duration::now_millis;
use horizon_server_files::user_lists::{BanList, IpBanList, NameAndId, OpList, WhiteList};
use mod_api::{BanRefusal, Flow, Hooks, LoginBan, ModEntry, ServerHost};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

type Ran = Arc<Mutex<Vec<&'static str>>>;

/// Registers `kick <target:player>`, claims vanilla's `kick`, and runs it by noting its id.
struct Kicker {
    id: &'static str,
    ran: Ran,
}

#[mod_api::__subscriptions]
impl Hooks for Kicker {
    fn register_commands(
        &self,
        _: &mut dyn ServerHost,
        event: &mut mod_api::RegisterCommandsEvent<'_>,
    ) {
        event
            .commands
            .push(mod_api::Command::op("kick <target:player>", 3));
    }
    fn replace_vanilla_commands(
        &self,
        _: &mut dyn ServerHost,
        event: &mut mod_api::ReplaceVanillaCommandsEvent<'_>,
    ) {
        event.roots.push("kick".to_owned());
    }
    fn run_mod_command(
        &self,
        _: &mut dyn ServerHost,
        event: &mut mod_api::RunModCommandEvent<'_>,
    ) -> Flow {
        if event.command.literals.first().map(String::as_str) != Some("kick") {
            return Flow::Continue;
        }
        self.ran.lock().unwrap().push(self.id);
        Flow::Cancel
    }
}

fn kickers(ids: &[&'static str], ran: &Ran) -> mod_api::Mods {
    ids.iter()
        .map(|&id| {
            ModEntry::new(
                id,
                Box::new(Kicker {
                    id,
                    ran: ran.clone(),
                }),
            )
        })
        .collect::<Vec<_>>()
        .into()
}

fn rebuild(game: &mut super::Game<'_>) {
    game.build_native_commands(&game.level.enabled_features.clone());
}

fn pending(game: &super::Game<'_>, conn: u32) -> bool {
    game.lan
        .as_ref()
        .unwrap()
        .hub
        .guest(conn)
        .unwrap()
        .disconnect_pending
}

#[test]
#[ignore = "daily"]
fn a_dedicated_servers_mod_takes_over_a_vanilla_root() {
    let ran = Ran::default();
    mod_platform::testing::with_mods(kickers(&["punish"], &ran), || {
        with_guests(|game| {
            game.build_registries();
            game.options.dedicated = Some(Vec::new());
            rebuild(game);
            assert_eq!(game.native_commands.taken("kick"), Some("punish"));
            assert!(game.native_commands.conflicts().is_empty());
            assert_eq!(game.native_commands.level("kick"), Some(3));
            // `run_command` (the console's path too) and a player's command reach the mod, and
            // vanilla's kick never runs.
            assert!(game.native_run_command("kick guest13"));
            assert_eq!(
                game.as_guest(12, |g| g.perform_native_command(12, 3, "kick guest13")),
                Some(true)
            );
            assert_eq!(*ran.lock().unwrap(), ["punish", "punish"]);
            assert!(!pending(game, 13));
            // A LAN host keeps vanilla's: the mod isn't asked, and vanilla's kick runs.
            game.options.dedicated = None;
            rebuild(game);
            assert_eq!(game.native_commands.taken("kick"), None);
            assert!(game.native_run_command("kick guest13"));
            assert_eq!(ran.lock().unwrap().len(), 2);
            assert!(pending(game, 13));
        });
    });
}

#[test]
#[ignore = "daily"]
fn two_claims_need_an_override_and_only_its_mod_runs() {
    let ran = Ran::default();
    mod_platform::testing::with_mods(kickers(&["first", "second"], &ran), || {
        with_guests(|game| {
            game.build_registries();
            game.options.dedicated = Some(Vec::new());
            rebuild(game);
            // No `command-override.kick`: neither gets it, and the server would refuse to start.
            assert_eq!(game.native_commands.taken("kick"), None);
            let conflicts = game.native_commands.conflicts();
            assert_eq!(conflicts.len(), 1);
            assert!(
                conflicts[0].contains("first and second") && conflicts[0].contains("/kick"),
                "{conflicts:?}"
            );
            game.native_commands.overrides =
                HashMap::from([("kick".to_owned(), "second".to_owned())]);
            rebuild(game);
            assert_eq!(game.native_commands.taken("kick"), Some("second"));
            assert!(game.native_commands.conflicts().is_empty());
            // `first` is asked first and would take it: only `second` hears it.
            assert!(game.native_run_command("kick guest13"));
            assert_eq!(*ran.lock().unwrap(), ["second"]);
        });
    });
}

fn lists(dir: &std::path::Path) -> Arc<Mutex<crate::game::dedicated::Lists>> {
    Arc::new(Mutex::new(crate::game::dedicated::Lists {
        ops: OpList::new(dir.join("ops.json")),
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

fn scratch(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("horizon-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
#[ignore = "daily"]
fn a_mod_bans_and_unbans_players_and_addresses_in_vanillas_files() {
    with_guests(|game| {
        assert_eq!(
            game.ban_player(12, "guest12", None, "Mod", None),
            Err(BanRefusal::NotDedicated)
        );
        let dir = scratch("mod-ban-lists");
        let lists = lists(&dir);
        game.server_lists = Some(lists.clone());
        game.lan
            .as_mut()
            .unwrap()
            .hub
            .update_guest(13, |g| g.address = "192.0.2.13:25565".parse().unwrap())
            .unwrap();

        // An offline player, for good, and an online one, who is kicked.
        let offline = game
            .ban_player(99, "Gone", Some("alts"), "Staff", None)
            .unwrap();
        assert_eq!((offline.source.as_str(), offline.expires), ("Staff", None));
        let until = now_millis() + 3_600_000;
        game.ban_player(12, "guest12", None, "", Some(until))
            .unwrap();
        assert!(pending(game, 12));
        assert_eq!(
            game.ban_player(12, "guest12", None, "", None),
            Err(BanRefusal::AlreadyBanned)
        );
        assert_eq!(
            game.ban_player(50, "Late", None, "", Some(now_millis() - 1)),
            Err(BanRefusal::Expired)
        );
        let entry = game.ban_entry(12).unwrap();
        assert_eq!((entry.expires, entry.reason), (Some(until), None));
        let mut banned: Vec<u128> = game.bans().iter().map(|ban| ban.uuid).collect();
        banned.sort_unstable();
        assert_eq!(banned, [12, 99]);
        // The file is vanilla's.
        let file = std::fs::read_to_string(dir.join("banned-players.json")).unwrap();
        assert!(file.contains("\"reason\": \"alts\"") && file.contains("\"expires\": \"forever\""));

        // An address: the player on it is kicked and named; another spelling finds the entry.
        assert_eq!(
            game.ban_ip("not an address", None, "", None),
            Err(BanRefusal::InvalidAddress)
        );
        assert_eq!(
            game.ban_ip("192.0.2.13", Some("vpn"), "", None),
            Ok(vec![13])
        );
        assert!(pending(game, 13));
        assert_eq!(
            game.ip_ban_entry("::ffff:192.0.2.13").map(|ban| ban.reason),
            Some(Some("vpn".to_owned()))
        );
        assert_eq!(game.ip_bans().len(), 1);

        assert!(game.unban_player(12));
        assert!(!game.unban_player(12));
        assert!(game.unban_ip("192.0.2.13"));
        assert!(game.ip_bans().is_empty());
        let user = NameAndId {
            id: 99,
            name: "Gone".into(),
        };
        assert!(lists.lock().unwrap().bans.contains(&user));
        std::fs::remove_dir_all(dir).unwrap();
    });
}

/// `banned-ips.json` as vanilla writes it spells `::1` as `0:0:0:0:0:0:0:1`: the mod's calls find it.
#[test]
#[ignore = "daily"]
fn an_address_ban_is_found_by_any_spelling_of_the_address() {
    with_guests(|game| {
        let dir = scratch("mod-ban-spelling");
        let lists = lists(&dir);
        lists
            .lock()
            .unwrap()
            .ip_bans
            .load_str(
                r#"[{"ip":"0:0:0:0:0:0:0:1","created":"2026-01-01 00:00:00 +0000","source":"Console","expires":"forever","reason":"x"}]"#,
            )
            .unwrap();
        game.server_lists = Some(lists);
        assert_eq!(
            game.ban_ip("::1", None, "", None),
            Err(BanRefusal::AlreadyBanned)
        );
        assert_eq!(game.ip_bans().len(), 1);
        assert!(game.unban_ip("::1"));
        assert!(game.ip_bans().is_empty());
        assert!(!game.unban_ip("::1"));
        std::fs::remove_dir_all(dir).unwrap();
    });
}

/// Answers a player ban's refusal with its own screen; leaves an address ban's to vanilla.
struct BanScreen;

#[mod_api::__subscriptions]
impl Hooks for BanScreen {
    fn player_login_refused(
        &self,
        _: &mut dyn ServerHost,
        event: &mut mod_api::PlayerLoginRefusedEvent<'_>,
    ) -> Option<mod_api::Text> {
        match event.ban {
            LoginBan::Player(ban) => Some(mod_api::Text::literal(format!(
                "{} is banned by {}: {}",
                event.name,
                ban.source,
                ban.reason.as_deref().unwrap_or("-")
            ))),
            _ => None,
        }
    }
}

#[test]
#[ignore = "daily"]
fn a_mod_writes_the_ban_screen_of_a_refused_login() {
    use crate::game::dedicated::ban_screen::{BAN_SCREEN, Ban};
    use horizon_server_files::user_lists::BanEntry;
    let mods: mod_api::Mods = vec![ModEntry::new("screen", Box::new(BanScreen))].into();
    mod_platform::testing::with_mods(mods, || {
        with_guests(|game| {
            game.options.dedicated = Some(Vec::new());
            // The first answer tells the gate a mod listens.
            game.answer_ban_screens();
            let steve = NameAndId {
                id: 7,
                name: "Steve".into(),
            };
            let vanilla = horizon_core::nbt::Tag::String("vanilla".into());
            let refused = std::thread::spawn({
                let (steve, vanilla) = (steve.clone(), vanilla.clone());
                move || {
                    let ip = "203.0.113.9".parse().unwrap();
                    let player = Ban::Player(BanEntry::new(
                        steve.clone(),
                        Some("Op".into()),
                        None,
                        Some("griefing".into()),
                    ));
                    let address = Ban::Ip(BanEntry::new(
                        "203.0.113.9".to_owned(),
                        Some("Op".into()),
                        None,
                        None,
                    ));
                    [player, address].map(|ban| {
                        BAN_SCREEN.text(
                            &steve,
                            ip,
                            ban,
                            vanilla.clone(),
                            std::time::Duration::from_secs(5),
                        )
                    })
                }
            });
            while !refused.is_finished() {
                game.answer_ban_screens();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let [player, address] = refused.join().unwrap();
            let mine = horizon_client::lan::data::component_nbt(
                &Text::literal("Steve is banned by Op: griefing").component(),
            );
            assert_eq!(player, mine);
            assert_eq!(address, vanilla);
            BAN_SCREEN.set_listened(false);
        });
    });
}

/// Registers `kick <target:player>` at `level`, gated by a node (`register_node_commands`), claims
/// vanilla's `kick`, and runs it by noting its id.
struct NodeKicker {
    id: &'static str,
    level: u8,
    ran: Ran,
}

#[mod_api::__subscriptions]
impl Hooks for NodeKicker {
    fn register_node_commands(
        &self,
        _: &mut dyn ServerHost,
        event: &mut mod_api::RegisterNodeCommandsEvent<'_>,
    ) {
        let node = mod_api::PermissionNode {
            name: format!("{}.kick", self.id),
            value_type: mod_api::PermissionValueType::Boolean,
        };
        event
            .commands
            .push(mod_api::Command::op("kick <target:player>", self.level).with_node(&node));
    }
    fn replace_vanilla_commands(
        &self,
        _: &mut dyn ServerHost,
        event: &mut mod_api::ReplaceVanillaCommandsEvent<'_>,
    ) {
        event.roots.push("kick".to_owned());
    }
    fn run_mod_command(
        &self,
        _: &mut dyn ServerHost,
        event: &mut mod_api::RunModCommandEvent<'_>,
    ) -> Flow {
        if event.command.literals.first().map(String::as_str) != Some("kick") {
            return Flow::Continue;
        }
        self.ran.lock().unwrap().push(self.id);
        Flow::Cancel
    }
}

#[test]
#[ignore = "daily"]
fn a_taken_root_keeps_only_its_owners_node_gated_usages() {
    let ran = Ran::default();
    let entry = |id, level| {
        ModEntry::new(
            id,
            Box::new(NodeKicker {
                id,
                level,
                ran: ran.clone(),
            }),
        )
    };
    let mods: mod_api::Mods = vec![entry("loser", 1), entry("punish", 3)].into();
    mod_platform::testing::with_mods(mods, || {
        with_guests(|game| {
            game.build_registries();
            game.options.dedicated = Some(Vec::new());
            game.native_commands.overrides =
                HashMap::from([("kick".to_owned(), "punish".to_owned())]);
            rebuild(game);
            assert_eq!(game.native_commands.taken("kick"), Some("punish"));
            // The owner's usage is in the tree (level 3), the other claimant's level-1 usage is
            // not, and a run reaches only the owner.
            assert_eq!(game.native_commands.level("kick"), Some(3));
            assert!(game.native_run_command("kick guest13"));
            assert_eq!(*ran.lock().unwrap(), ["punish"]);
            assert!(!pending(game, 13));
        });
    });
}
