//! Writes to a living entity for native server mods, through a `LivingRef`
//! (docs/modding/src/how-to/native-mods.md, "Entity and level handles"): `LivingEntity.swing`,
//! the arrows and bee stingers stuck in a player or a mob (`setArrowCount`,
//! `setStingerCount`, `removeArrowTime`, `removeStingerTime`),
//! `Mob.setLeftHanded`, `Mob.setCanPickUpLoot`, `useItemRemaining`,
//! `getUsedItemHand`, `startUsingItem` and `releaseUsingItem`, a player's
//! Riptide spin (`startAutoSpinAttack`) and the style and colour of a
//! waypoint (`Waypoint.Icon`). Reads return None and writes false for a stale
//! handle, on a client, and for a kind Horizon keeps no such state for (each
//! doc says which).
use super::{Game, commands::Target};
use horizon_client::first_person::{Hand, SwingAnimation};
use horizon_client::lan::waypoints::Icon;
use horizon_client::mobs::{spear_use, stuck::Stuck};
use mod_api::{Identifier, LivingRef};

impl Game<'_> {
    /// The UUID of the player a living handle names.
    fn native_living_player(&mut self, living: LivingRef) -> Option<u128> {
        match self.native_living_target(living)? {
            Target::Player => Some(self.native_acting_id()),
            Target::Guest(conn) => self.command_guest(conn).map(|g| g.uuid),
            _ => None,
        }
    }
    /// Runs `f` with the player a handle names acting, None when it didn't run.
    fn native_living_as_player<T>(
        &mut self,
        living: LivingRef,
        f: impl FnOnce(&mut Self) -> T,
    ) -> Option<T> {
        let uuid = self.native_living_player(living)?;
        let mut out = None;
        self.native_as_player(uuid, |game| out = Some(f(game)));
        out
    }
    /// What is stuck in the player or the mob a handle names.
    fn native_living_stuck(&mut self, living: LivingRef) -> Option<&mut Stuck> {
        match self.native_living_target(living)? {
            Target::Player => Some(&mut self.combat.stuck),
            Target::Guest(conn) => Some(&mut self.guest_combat.entry(conn).or_default().stuck),
            Target::Mob(id) => self
                .mobs
                .iter_mut()
                .find(|m| m.id == id)
                .map(|m| &mut m.extra.stuck),
            _ => None,
        }
    }

    /// `Entity.setSprinting` for a mob: sets its shared sprinting flag and
    /// marks it for sync, so tracking players see it. False for players and
    /// guests (their own client reports the sprint), armor stands, the dragon
    /// and a stale handle.
    pub(super) fn living_set_sprinting(&mut self, living: LivingRef, sprinting: bool) -> bool {
        let Some(Target::Mob(id)) = self.native_living_target(living) else {
            return false;
        };
        self.mobs.iter_mut().find(|m| m.id == id).is_some_and(|m| {
            m.extra.sprinting = sprinting;
            m.needs_sync = true;
            true
        })
    }

    /// `LivingEntity.swing(hand, DEFAULT, sendToSwingingEntity)`: starts the
    /// arm swing (shortened by haste, lengthened by mining fatigue) unless
    /// one is under way and past its first half, and tells the players
    /// around at the end of the tick, and the swinger too when
    /// `send_to_self`. True when a swing started. Mobs and players; false
    /// for armor stands and the dragon, and for a player other than the
    /// acting one while another player acts.
    pub(super) fn living_swing(
        &mut self,
        living: LivingRef,
        hand: Hand,
        send_to_self: bool,
    ) -> bool {
        match self.native_living_target(living) {
            Some(Target::Mob(id)) => {
                self.mobs.iter_mut().find(|m| m.id == id).is_some_and(|m| {
                    m.swing_hand_modified(hand == Hand::Off, SwingAnimation::DEFAULT)
                })
            }
            Some(Target::Player | Target::Guest(_)) => {
                let Some(uuid) = self.native_living_player(living) else {
                    return false;
                };
                let mut started = false;
                self.native_as_player(uuid, |game| {
                    let before = game.swings_started;
                    game.swing_hand(hand, SwingAnimation::DEFAULT);
                    started = game.swings_started != before;
                    let current = game.swing.current;
                    if let (true, true, Some(c), Some(id)) =
                        (started, send_to_self, current, game.lan_acting_entity)
                    {
                        game.guest_packets.push(super::lan_actions::swing_packet(
                            id as i32,
                            c.hand,
                            c.animation,
                        ));
                    }
                });
                started
            }
            _ => false,
        }
    }

    /// `LivingEntity.getArrowCount`: the arrows stuck in a player or a mob.
    /// None for armor stands and the dragon, which Horizon keeps no count
    /// for.
    pub(super) fn living_arrow_count(&mut self, living: LivingRef) -> Option<i32> {
        Some(self.native_living_stuck(living)?.arrows)
    }
    /// `LivingEntity.setArrowCount`: players around see the arrows (vanilla
    /// does not limit the count). False for armor stands and the dragon.
    pub(super) fn living_set_arrow_count(&mut self, living: LivingRef, count: i32) -> bool {
        self.native_living_stuck(living)
            .map(|s| s.arrows = count)
            .is_some()
    }
    /// `LivingEntity.getStingerCount`: the bee stingers stuck in a player or
    /// a mob. None for armor stands and the dragon.
    pub(super) fn living_stinger_count(&mut self, living: LivingRef) -> Option<i32> {
        Some(self.native_living_stuck(living)?.stingers)
    }
    /// `LivingEntity.setStingerCount`: players around see the stingers. False
    /// for armor stands and the dragon.
    pub(super) fn living_set_stinger_count(&mut self, living: LivingRef, count: i32) -> bool {
        self.native_living_stuck(living)
            .map(|s| s.stingers = count)
            .is_some()
    }
    /// `LivingEntity.removeArrowTime`: the ticks until the next arrow falls
    /// out of a player or a mob; at 0 or less it restarts at
    /// `20 * (30 - arrows)`. False for armor stands and the dragon.
    pub(super) fn living_set_arrow_removal_ticks(&mut self, living: LivingRef, ticks: i32) -> bool {
        self.native_living_stuck(living)
            .map(|s| s.remove_arrow_time = ticks)
            .is_some()
    }
    /// `LivingEntity.removeStingerTime`, as `set_arrow_removal_ticks` for the
    /// stingers.
    pub(super) fn living_set_stinger_removal_ticks(
        &mut self,
        living: LivingRef,
        ticks: i32,
    ) -> bool {
        self.native_living_stuck(living)
            .map(|s| s.remove_stinger_time = ticks)
            .is_some()
    }

    /// `LivingEntity.getUseItemRemainingTicks`: the ticks left of the item a
    /// player or a mob uses, 0 when it uses none. A mob's is the item's use
    /// duration less the ticks its use counter has run. None for armor stands
    /// and the dragon.
    pub(super) fn living_item_use_remaining(&self, living: LivingRef) -> Option<i32> {
        match self.native_living_target(living)? {
            Target::Player => Some(super::item_use::remaining_of(self.using, self.use_duration)),
            Target::Guest(conn) => Some(self.lan.as_ref()?.play.get(&conn)?.use_remaining()),
            Target::Mob(id) => self.mob_item_use_remaining(id),
            _ => None,
        }
    }
    /// Sets `LivingEntity.useItemRemaining` of the item a player uses (the
    /// way a mod's tick moves the end of the use): at 1 the use completes on
    /// the next tick, at 0 or less it runs until the player lets go, as in
    /// vanilla. It moves the deadline the use-item Tick hook moves, so only
    /// the uses that count it (food, drink, mod items) follow it: shield, bow,
    /// trident, spear, instrument and bundle uses ignore it, and a call from
    /// inside the Tick hook itself is overwritten by that hook's result.
    ///
    /// A mob's use never runs out, so the write moves its use counter to where
    /// `ticks` are left; what reads the counter (a spear's stabs, a bow's draw)
    /// follows it. False when the entity uses nothing, and for armor stands and
    /// the dragon.
    pub(super) fn living_set_item_use_remaining(&mut self, living: LivingRef, ticks: i32) -> bool {
        match self.native_living_target(living) {
            Some(Target::Mob(id)) => self.mob_set_item_use_remaining(id, ticks),
            Some(Target::Player) => {
                super::item_use::set_remaining(self.using, &mut self.use_duration, ticks)
            }
            Some(Target::Guest(conn)) => self
                .lan
                .as_mut()
                .and_then(|h| h.play.get_mut(&conn))
                .is_some_and(|p| p.set_use_remaining(ticks)),
            _ => false,
        }
    }
    /// `LivingEntity.getUsedItemHand` while `isUsingItem`: the hand of the item
    /// a player or a mob uses, None when it uses none. On a client, the local
    /// player's only.
    pub(in crate::game) fn living_used_item_hand(&self, living: LivingRef) -> Option<Hand> {
        match self.native_living_read_target(living)? {
            Target::Player => self.used_hand(),
            Target::Guest(conn) => self.lan.as_ref()?.play.get(&conn)?.used_hand(),
            Target::Mob(id) => {
                let mob = self.mobs.iter().find(|m| m.id == id)?;
                spear_use::is_using_item(mob).then_some(if mob.extra.using_off_hand {
                    Hand::Off
                } else {
                    Hand::Main
                })
            }
            _ => None,
        }
    }
    /// `LivingEntity.startUsingItem`: starts using the item in `hand`, for its
    /// `getUseDuration` as a mod's use-item Start hook left it, without the
    /// item's own `use` (no ammo check, no sound). True when the use started:
    /// false for an empty hand, a use under way, a refused Start, armor stands
    /// and the dragon, and a player other than the acting one while another
    /// player acts.
    ///
    /// A player's client lets go of a use whose button isn't down, as in
    /// vanilla (`Minecraft.handleKeybinds`), so that use lasts until its next
    /// tick, which releases it; an item with no use of its own ends then too.
    /// A mob's use shows and its goals see it, but it never runs out: only
    /// `release_using_item` or a goal ends it. False for a piglin with
    /// something in its off hand and a drinking witch, whose counter is their
    /// own timer.
    pub(in crate::game) fn living_start_using_item(
        &mut self,
        living: LivingRef,
        hand: Hand,
    ) -> bool {
        match self.native_living_target(living) {
            Some(Target::Mob(id)) => self.start_mob_using_item(id, hand),
            Some(Target::Player | Target::Guest(_)) => self
                .native_living_as_player(living, |game| {
                    game.with_hand(hand, Self::start_using_item)
                })
                .unwrap_or(false),
            _ => false,
        }
    }
    /// `LivingEntity.releaseUsingItem`: lets go of the item in use as the use
    /// button does: the use-item Stop hook, the item's own release (a player's
    /// bow or trident shoots by how long it was held) and a mod's
    /// `release_using`, then the use is over. True when a use was released:
    /// false when none runs, for armor stands and the dragon, and for a player
    /// other than the acting one while another player acts. A mob's bow or
    /// trident has no release of its own, as in vanilla.
    pub(in crate::game) fn living_release_using_item(&mut self, living: LivingRef) -> bool {
        match self.native_living_target(living) {
            Some(Target::Mob(id)) => self.release_mob_using_item(id),
            Some(Target::Player | Target::Guest(_)) => self
                .native_living_as_player(living, Self::release_using_item)
                .unwrap_or(false),
            _ => false,
        }
    }

    /// `LivingEntity.startAutoSpinAttack(ticks, damage)` of a player: the
    /// spin of a Riptide launch for `ticks` ticks, ended by the first mob its
    /// box touches, which takes `damage`. Its motion counts it down and the
    /// players around see the spin (living flag 4). A `ticks` of 0 or less ends
    /// the spin and clears its damage. False for the other kinds, a dead
    /// player and a non-finite `damage`.
    pub(in crate::game) fn living_set_riptiding(
        &mut self,
        living: LivingRef,
        ticks: i32,
        damage: f32,
    ) -> bool {
        if !damage.is_finite() {
            return false;
        }
        self.native_living_as_player(living, |game| {
            let Some(p) = game.player.as_mut() else {
                return false;
            };
            p.auto_spin_attack_ticks = ticks.max(0);
            p.auto_spin_attack_dmg = if ticks > 0 { damage } else { 0.0 };
            true
        })
        .unwrap_or(false)
    }

    /// `/waypoint modify <entity> style`: `edit` changes the icon of the
    /// waypoint a handle names, which is then tracked again. False for the
    /// dragon.
    fn native_edit_waypoint_icon(
        &mut self,
        living: LivingRef,
        edit: impl FnOnce(&mut Icon),
    ) -> bool {
        match self.native_living_target(living) {
            Some(t @ (Target::Player | Target::Guest(_) | Target::Mob(_) | Target::Stand(_))) => {
                let mut icon = self.waypoint_icon(t);
                edit(&mut icon);
                self.set_waypoint_icon(t, icon);
                true
            }
            _ => false,
        }
    }
    /// `Waypoint.Icon.style` of the waypoint a handle names, as
    /// `/waypoint modify <entity> style` sets it: a player's reaches the
    /// players it transmits to. False for the dragon.
    pub(in crate::game) fn living_set_waypoint_style(
        &mut self,
        living: LivingRef,
        style: &Identifier,
    ) -> bool {
        self.native_edit_waypoint_icon(living, |icon| icon.style = style.to_string())
    }
    /// `Waypoint.Icon.color` of the waypoint a handle names: the RGB colour,
    /// or none to show a player in their team's colour. False for the dragon.
    pub(in crate::game) fn living_set_waypoint_color(
        &mut self,
        living: LivingRef,
        rgb: Option<u32>,
    ) -> bool {
        self.native_edit_waypoint_icon(living, |icon| {
            icon.color = rgb.map(|rgb| (rgb & 0xFF_FFFF) as i32);
        })
    }
}

#[cfg(test)]
mod tests {
    
    
    
    use super::Stuck;
    
    
    
    
    
    
    



    #[test]
    fn a_huge_stuck_count_ticks_without_overflow() {
        let mut stuck = Stuck {
            arrows: i32::MAX,
            stingers: i32::MIN + 1,
            ..Stuck::default()
        };
        stuck.tick();
        assert!(stuck.arrows >= i32::MAX - 1);
    }

}

