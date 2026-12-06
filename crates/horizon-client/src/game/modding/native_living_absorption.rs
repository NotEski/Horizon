//! A living entity's absorption amount for native server mods, through a
//! `LivingRef` (docs/modding/src/how-to/native-mods.md, "Entity and level
//! handles"): `LivingEntity.getAbsorptionAmount` and `setAbsorptionAmount`.
//! The read answers on both sides for the local player; the write is
//! server only, journaled like `living_set_health`.
use super::Game;
use super::commands::Target;
use mod_api::LivingRef;

impl Game<'_> {
    /// The entity's absorption amount (`LivingEntity.getAbsorptionAmount`).
    /// During a player's turn only that player resolves, as for health. None
    /// for a stale handle, an armor stand or the dragon (they carry none).
    pub(super) fn living_absorption(&self, living: LivingRef) -> Option<f32> {
        match self.native_living_read_target(living)? {
            Target::Player => Some(self.player.as_ref()?.health.absorption()),
            Target::Guest(conn) => {
                let guest = self.command_guest(conn)?;
                Some(
                    guest
                        .motion
                        .as_ref()
                        .map_or(guest.saved_absorption.unwrap_or(0.0), |m| {
                            m.health.absorption()
                        }),
                )
            }
            Target::Mob(id) => self
                .mobs
                .iter()
                .find(|m| m.id == id && !m.removed)
                .map(|m| m.absorption),
            _ => None,
        }
    }

    /// Sets the entity's absorption amount (`LivingEntity.setAbsorptionAmount`),
    /// cut to `0..=max_absorption`. No heal or damage hook runs. A player's new
    /// amount reaches their client and the trackers through the synced data.
    /// False for a stale handle, a non-finite amount, an armor stand or the
    /// dragon.
    pub(super) fn living_set_absorption(&mut self, living: LivingRef, amount: f32) -> bool {
        if !amount.is_finite() {
            return false;
        }
        match self.native_living_target(living) {
            Some(t @ (Target::Player | Target::Guest(_))) => self
                .for_player(t, |g| {
                    g.player.as_ref()?;
                    g.journal_player_health();
                    g.player.as_mut()?.set_health(amount, true).ok()
                })
                .flatten()
                .is_some(),
            Some(Target::Mob(id)) => {
                self.journal_mob_health(id);
                let Some(m) = self.mobs.iter_mut().find(|m| m.id == id && !m.removed) else {
                    return false;
                };
                let max = horizon_client::mobs::armor::max_absorption(m);
                m.absorption = if amount < 0.0 {
                    0.0
                } else {
                    amount.min(max.max(0.0))
                };
                m.needs_sync = true;
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    
    
    
    
    

}
