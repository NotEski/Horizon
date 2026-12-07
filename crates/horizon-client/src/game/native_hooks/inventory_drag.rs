use super::*;

/// The hook points. Each does nothing in Horizon.
impl Game<'_> {
    /// `player` ended a drag of kind `kind` over the window slots `slots` of window `window` (0:
    /// their inventory menu), before the game spreads the stack. `carried` is their cursor stack.
    /// Set `canceled` and the drag ends empty: nothing moves and the menu and the cursor are sent
    /// again. Their state is swapped in. Server-side.
    pub(in crate::game) fn native_inventory_drag(
        &mut self,
        call: mod_api::__private::InventoryDragCall<'_>,
    ) {
        self.fire_inventory_drag(call);
    }
}

#[cfg(test)]
mod inventory_drag_tests {
    use super::*;
    use crate::game::native_guest_turn_tests::with_guests;
    use horizon_client::lan::menu::Slots;
    use horizon_protocol::packets::play::{ContainerClick, Serverbound};
    use mod_api::{Flow, Hooks, InventoryDragEvent, ModEntry, ServerHost};
    use mod_platform::testing::with_mods;
    use std::sync::{Arc, Mutex};

    /// Records every drag it hears (window, kind, slots) and cancels the ones over slot 0.
    struct Guard(Arc<Mutex<Vec<(i32, i32, Vec<i32>)>>>);
    #[mod_api::__subscriptions]
    impl Hooks for Guard {
        fn inventory_drag(
            &self,
            _: &mut dyn ServerHost,
            event: &mut InventoryDragEvent<'_>,
        ) -> Flow {
            self.0
                .lock()
                .unwrap()
                .push((event.window, event.kind, event.slots.to_vec()));
            if event.slots.contains(&0) {
                Flow::Cancel
            } else {
                Flow::Continue
            }
        }
    }

    /// The four packets of a drag: start, one add per slot, end.
    fn drag(window: i32, slots: &[i16]) -> Vec<Serverbound> {
        let packet = |slot: i16, button: i16| {
            Serverbound::ContainerClick(ContainerClick {
                container: window,
                state: 0,
                slot,
                button: button as _,
                input: 5,
                changed: Vec::new(),
                carried: None,
            })
        };
        let mut packets = vec![packet(-999, 0)];
        packets.extend(slots.iter().map(|&s| packet(s, 1)));
        packets.push(packet(-999, 2));
        packets
    }

    /// A drag of 8 stone over chest slots 0 and 1 is heard once, at its end, with those slots and
    /// canceled: the chest stays empty, the cursor keeps its stone and no drag stays open. A drag
    /// over slots 1 and 2 is heard and runs: the stone is split between them.
    #[test]
    #[ignore = "daily"]
    fn a_canceled_drag_changes_nothing_and_ends_empty() {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let mods = vec![ModEntry::new("drag_guard", Box::new(Guard(heard.clone())))];
        with_mods(mods.into(), || {
            with_guests(|game| {
                let pos = (1, 64, 1);
                game.world.chunks.insert(
                    (0, 0),
                    std::sync::Arc::new(horizon_client::chunk::Chunk::empty(0, 0)),
                );
                let stone = game
                    .pack
                    .assets
                    .registry
                    .default_state("minecraft:stone")
                    .unwrap();
                game.world.set(pos.0, pos.1, pos.2, stone).unwrap();
                game.world.block_entities.insert(
                    pos,
                    horizon_client::containers::BlockEntity::Chest(vec![None; 27]),
                );
                let host = game.lan.as_mut().unwrap();
                host.hub.open_container(
                    12,
                    "minecraft:generic_9x3",
                    horizon_core::nbt::Tag::String("test".into()),
                    pos,
                    Slots::Block(pos),
                    vec![None; 27],
                    None,
                );
                let window = host.hub.guests[0].menu.as_ref().unwrap().window;
                host.hub.guests.update(0, |guest| {
                    guest.carried = Some(ItemStack::new("minecraft:stone", 8))
                });
                let chest = |game: &crate::game::Game<'_>, slot: usize| {
                    game.world.block_entities.get(&pos).unwrap().slots()[slot]
                        .as_ref()
                        .map_or(0, |s| s.count)
                };
                for packet in drag(window, &[0, 1]) {
                    game.lan_guest_packet(12, packet);
                }
                assert_eq!((chest(game, 0), chest(game, 1)), (0, 0));
                let hub = &game.lan.as_ref().unwrap().hub;
                assert_eq!(hub.guests[0].carried.as_ref().map(|c| c.count), Some(8));
                assert!(hub.open_drag(12, window).is_none());
                for packet in drag(window, &[1, 2]) {
                    game.lan_guest_packet(12, packet);
                }
                assert_eq!((chest(game, 1), chest(game, 2)), (4, 4));
                assert_eq!(
                    *heard.lock().unwrap(),
                    [(window, 0, vec![0, 1]), (window, 0, vec![1, 2])]
                );
            });
        });
    }

    /// A drag over a mod's menu is heard with the slots it covered and canceled, and the cursor
    /// keeps its stack.
    #[test]
    #[ignore = "daily"]
    fn a_drag_over_a_mod_menu_is_heard_and_can_be_canceled() {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let mods = vec![ModEntry::new("drag_guard", Box::new(Guard(heard.clone())))];
        with_mods(mods.into(), || {
            with_guests(|game| {
                let host = game.lan.as_mut().unwrap();
                let window = host
                    .hub
                    .open_native_menu(12, 3, horizon_core::nbt::Tag::String("test".into()), vec![])
                    .unwrap();
                host.hub.guests.update(0, |guest| {
                    guest.carried = Some(ItemStack::new("minecraft:stone", 8))
                });
                for packet in drag(window, &[0, 5]) {
                    game.lan_guest_packet(12, packet);
                }
                let hub = &game.lan.as_ref().unwrap().hub;
                assert_eq!(hub.guests[0].carried.as_ref().map(|c| c.count), Some(8));
                assert!(hub.open_drag(12, window).is_none());
                assert_eq!(*heard.lock().unwrap(), [(window, 0, vec![0, 5])]);
            });
        });
    }
}
