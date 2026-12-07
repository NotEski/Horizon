use super::*;

/// The hook points. Each does nothing in Horizon.
impl Game<'_> {
    /// `player` clicked slot `slot` of the menu a mod opened in window `window` with `button` and
    /// click type `mode`, before anything acts on it. `carried` is their cursor stack and `clicked`
    /// the stack their client was last sent for that slot. Set `canceled` and the click is not
    /// told to `menu_clicked`, no backed slot answers it, and the menu and the cursor are sent
    /// again. Their state is swapped in. Server-side.
    pub(in crate::game) fn native_menu_click(
        &mut self,
        call: mod_api::__private::MenuClickCall<'_>,
    ) {
        self.fire_menu_click(call);
    }
}

#[cfg(test)]
mod menu_click_tests {
    use super::*;
    use crate::game::native_guest_turn_tests::with_guests;
    use horizon_protocol::packets::play::{ContainerClick, Serverbound};
    use mod_api::{Flow, Hooks, MenuClickEvent, MenuClickedEvent, ModEntry, ServerHost};
    use mod_platform::testing::with_mods;
    use std::sync::{Arc, Mutex};

    /// Records every click it hears (slot, mode, carried count) and cancels the ones in slot 0,
    /// and counts the clicks `menu_clicked` is told about.
    struct Guard(Arc<Mutex<Vec<(i32, i32, u32)>>>, Arc<Mutex<u32>>);
    #[mod_api::__subscriptions]
    impl Hooks for Guard {
        fn menu_click(&self, _: &mut dyn ServerHost, event: &mut MenuClickEvent<'_>) -> Flow {
            self.0.lock().unwrap().push((
                event.slot,
                event.mode,
                event.carried.map_or(0, |c| c.count()),
            ));
            if event.slot == 0 {
                Flow::Cancel
            } else {
                Flow::Continue
            }
        }

        fn menu_clicked(&self, _: &mut dyn ServerHost, _: &mut MenuClickedEvent) {
            *self.1.lock().unwrap() += 1;
        }
    }

    /// A click in slot 0 of a mod's menu is heard with the cursor stack and canceled: `menu_clicked`
    /// is not told. The same click in slot 1 is heard and goes on to `menu_clicked`.
    #[test]
    #[ignore = "daily"]
    fn a_canceled_menu_click_is_not_told_to_menu_clicked() {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let told = Arc::new(Mutex::new(0));
        let mods = vec![ModEntry::new(
            "menu_guard",
            Box::new(Guard(heard.clone(), told.clone())),
        )];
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
                let click = |slot: i16| {
                    Serverbound::ContainerClick(ContainerClick {
                        container: window,
                        state: 0,
                        slot,
                        button: 0,
                        input: 0,
                        changed: Vec::new(),
                        carried: None,
                    })
                };
                game.lan_guest_packet(12, click(0));
                game.run_native_menu_events();
                assert_eq!(*told.lock().unwrap(), 0);
                game.lan_guest_packet(12, click(1));
                game.run_native_menu_events();
                assert_eq!(*told.lock().unwrap(), 1);
                let carried = game.lan.as_ref().unwrap().hub.guests[0].carried.clone();
                assert_eq!(carried.map(|c| c.count), Some(8));
                assert_eq!(*heard.lock().unwrap(), [(0, 0, 8), (1, 0, 8)]);
            });
        });
    }
}
