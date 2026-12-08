//! A server mod's ban and mute (`native_player_moderation`), the mute's enforcement, and the text
//! `player_edit_book_text` hands a mod, against real LAN guests.

use super::native_guest_turn_tests::with_guests;
use horizon_client::items::ItemStack;
use horizon_protocol::packets::play::EditBook;
use horizon_server_files::duration::now_millis;
use horizon_server_files::mutes::MuteList;
use horizon_server_files::user_lists::{BanList, IpBanList, NameAndId, OpList, WhiteList};
use mod_api::{Flow, Hooks, ModEntry, PlayerEditBookTextEvent, ServerHost, prelude::*};
use std::sync::{Arc, Mutex};

fn scratch(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("horizon-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
#[ignore = "daily"]
fn a_mod_mute_refuses_chat_and_message_commands_and_never_shortens_a_longer_one() {
    with_guests(|game| {
        let a = game.players().server_players()[0];
        let until = now_millis() + 600_000;
        // No mutes list: not a dedicated server.
        assert!(!a.mute_until(game, until, "spam"));
        let dir = scratch("mod-mute");
        game.lan.as_mut().unwrap().hub.mutes = Some(MuteList::new(dir.join("mutes.json")));
        assert!(!a.muted(game));
        assert!(!a.mute_until(game, now_millis() - 1, "spam"));

        assert!(a.mute_until(game, until, "spam"));
        assert!(a.muted(game));
        assert!(!game.players().server_players()[1].muted(game));
        let hub = &game.lan.as_ref().unwrap().hub;
        assert!(hub.refuse_muted(0));
        assert!(!hub.refuse_muted(1));
        // A message command is refused with the chat; a command without a message is not.
        assert!(!game.command_allowed_if_muted(0, "msg guest13 hi"));
        assert!(game.command_allowed_if_muted(0, "list"));
        assert!(game.command_allowed_if_muted(1, "msg guest12 hi"));

        assert!(a.mute_until(game, now_millis() + 60_000, "shorter"));
        let mute = game.lan.as_ref().unwrap().hub.mutes.as_ref().unwrap();
        let mute = mute.get(a.uuid(), now_millis()).unwrap();
        assert_eq!(
            (mute.until, mute.reason.as_deref()),
            (Some(until), Some("spam"))
        );
        std::fs::remove_dir_all(dir).unwrap();
    });
}

#[test]
#[ignore = "daily"]
fn a_mod_ban_lasts_until_its_time_and_kicks_the_player() {
    with_guests(|game| {
        let a = game.players().server_players()[0];
        let until = now_millis() + 3_600_000;
        // No ban list: not a dedicated server.
        assert!(!a.ban_until(game, until, "slurs"));
        let dir = scratch("mod-ban");
        let lists = Arc::new(Mutex::new(crate::game::dedicated::Lists {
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
        }));
        game.server_lists = Some(lists.clone());

        assert!(a.ban_until(game, until, "slurs"));
        let user = NameAndId {
            id: a.uuid(),
            name: "guest12".into(),
        };
        let ban = lists.lock().unwrap().bans.get(&user).cloned().unwrap();
        assert_eq!(ban.expires, Some(until));
        assert_eq!(ban.reason.as_deref(), Some("slurs"));
        let guest = game.lan.as_ref().unwrap().hub.guest(12).unwrap();
        assert!(guest.disconnect_pending);
        assert!(
            !game
                .lan
                .as_ref()
                .unwrap()
                .hub
                .guest(13)
                .unwrap()
                .disconnect_pending
        );
        // The first ban stands.
        assert!(!a.ban_until(game, until + 3_600_000, "again"));
        std::fs::remove_dir_all(dir).unwrap();
    });
}

type Heard = Arc<Mutex<Vec<(Vec<String>, Option<String>)>>>;

/// Keeps what it hears, and refuses a signing titled "no".
struct Reader(Heard);

#[mod_api::__subscriptions]
impl Hooks for Reader {
    fn player_edit_book_text(
        &self,
        _: &mut dyn ServerHost,
        event: &mut PlayerEditBookTextEvent<'_>,
    ) -> Flow {
        self.0
            .lock()
            .unwrap()
            .push((event.page_texts.to_vec(), event.title.map(str::to_owned)));
        if event.title == Some("no") {
            Flow::Cancel
        } else {
            Flow::Continue
        }
    }
}

#[test]
#[ignore = "daily"]
fn player_edit_book_text_hands_a_mod_the_pages_and_the_title() {
    let heard = Heard::default();
    let mods = vec![ModEntry::new(
        "book_reader",
        Box::new(Reader(heard.clone())),
    )];
    mod_platform::testing::with_mods(mods.into(), || {
        with_guests(|game| {
            game.as_guest(12, |game| {
                *game.stack_in_mut(0) = Some(ItemStack::new("minecraft:writable_book", 1));
            })
            .unwrap();
            let item = |game: &mut super::Game<'_>| {
                game.as_guest(12, |game| game.stack_in(0).unwrap().item.to_string())
                    .unwrap()
            };
            let pages = vec!["first".to_owned(), "second".to_owned()];
            let edit = |title: Option<&str>| EditBook {
                slot: 0,
                pages: pages.clone(),
                title: title.map(str::to_owned),
            };

            game.lan_edit_book(12, edit(Some("no")));
            assert_eq!(item(game), "minecraft:writable_book");
            game.lan_edit_book(12, edit(Some("Diary")));
            assert_eq!(item(game), "minecraft:written_book");
            assert_eq!(
                *heard.lock().unwrap(),
                [
                    (pages.clone(), Some("no".to_owned())),
                    (pages.clone(), Some("Diary".to_owned())),
                ]
            );
        });
    });
}
