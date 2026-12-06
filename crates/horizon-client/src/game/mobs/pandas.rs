//! Pandas on the game side: the food they find on the ground and pick up
//! (`Mob.aiStep`, `Panda.pickUpItem`), the bamboo a player gives them
//! (`Panda.mobInteract`) and the start a sneeze gives the grown pandas about run on the
//! game's `PandaLevel` (`horizon_gameplay::pandas`, implemented below: the food tag is
//! the private `Game::panda_eats_from_ground`, which a mod can listen to); the crumbs and the sneeze a window
//! draws stay here.
use super::Game;
use horizon_client::{
    items::ItemStack,
    mobs::{Species, panda},
    particles::{ParticleOptions, ParticleType},
};
use horizon_gameplay::panda_level::PandaLevel;

impl Game<'_> {
    /// `Panda.canPickUpAndEat`'s tag.
    fn panda_eats_from_ground(&self, item: &str) -> bool {
        self.res
            .items()
            .item_tags
            .get("minecraft:panda_eats_from_ground")
            .is_some_and(|tag| tag.contains(item))
    }
    /// A panda takes what lies at its feet when its mouth is free, and
    /// looks for food within 6 and 8 blocks for `PandaSitGoal`.
    pub(super) fn tick_pandas(&mut self) {
        horizon_gameplay::pandas::tick_pandas(self);
    }
    /// `Panda.mobInteract` for a click with `item`; whether the click is taken.
    pub(super) fn interact_panda(&mut self, index: usize, item: &str) -> bool {
        horizon_gameplay::pandas::interact_panda(self, index, item)
    }
    /// `Panda.afterSneeze`: the grown pandas within 10 blocks of a cub jump.
    pub(super) fn panda_sneezed(&mut self, id: u32) {
        horizon_gameplay::pandas::panda_sneezed(self, id);
    }
    /// What a window draws of its pandas: the crumbs of a bite
    /// (`addEatingParticles`) and the sneeze's particle.
    pub(super) fn panda_effects(&mut self) {
        let mut bites = Vec::new();
        let mut sneezes = Vec::new();
        for m in self
            .mobs
            .iter_mut()
            .filter(|m| m.species() == Species::Panda)
        {
            let (crumbs, sneeze) = panda::effects(m);
            if let (Some(crumbs), Some(item)) = (
                crumbs,
                horizon_client::mobs::finalize::item(m, horizon_client::mobs::finalize::MAINHAND),
            ) {
                bites.push((item, crumbs));
            }
            sneezes.extend(sneeze);
        }
        for (item, crumbs) in bites {
            let options = self.item_particle(&ItemStack::new(&item, 1));
            for (at, velocity) in crumbs {
                self.particles.add(&options, at, velocity);
            }
        }
        let options = ParticleOptions::simple(ParticleType::Sneeze);
        for (at, velocity) in sneezes {
            self.particles.add(&options, at, velocity);
        }
    }
}

impl PandaLevel for Game<'_> {
    fn panda_eats_from_ground(&self, item: &str) -> bool {
        Game::panda_eats_from_ground(self, item)
    }
    fn is_creative(&self) -> bool {
        self.creative
    }
    fn panda_love_decision(&mut self, index: usize) -> Option<(usize, bool)> {
        self.animal_love_decision(index, true)
    }
    fn panda_in_love(&mut self, index: usize) {
        let panda = &self.mobs[index];
        let id = panda.id;
        let kind = super::native_hooks::mob_kind(panda);
        self.love_cause.insert(id, self.lan_acting);
        self.native_entity_enter_love_mode(id, &kind, self.lan_acting_uuid);
        // Animal.setInLove: entity event 18, the love hearts.
        if self.feeding_animal_index(index, id).is_some() {
            self.mob_event_particles(id, 18);
        }
    }
    fn consume_held(&mut self) {
        Game::consume_held(self);
    }
    fn after_mobs_lifted(&mut self) {
        #[cfg(test)]
        super::entity::taken_pass_tests::after_take(self);
    }
}

#[cfg(test)]
mod nested_spawn_tests {
}

