//! Client glue for sapling growth and bone meal: installs the live feature
//! registry, routes `BoneMealItem.useOn` through the behaviour library, and
//! crops a growing plant's head with shears (`ShearsItem.useOn`).
use super::{Game, native_hooks::BonemealAsk};
use horizon_client::{Result, items::ItemStack, vanillagen};
use horizon_core::{geometry::Direction, position::BlockPos};
use horizon_world::{level::classes::Class, worldgen::live::LiveFeatures};
use std::sync::Arc;

impl Game<'_> {
    /// Load the configured/placed feature registry used by saplings, fungi
    /// and bone meal (for fixtures: the plain bundle, unless one is installed; worlds install
    /// their own in `prepare_world`).
    pub(super) fn install_live_features(&self) {
        if self.res.behaviours().live_features().is_some() {
            return;
        }
        install_live_features(&self.res, &self.pack, &self.options, &Default::default());
    }
    /// `BonemealEvent` for the acting hand's bone meal `stack` on `pos`:
    /// the event's answer, and the stack as the mods left it, which goes
    /// back in the hand (`useItemOn` puts a creative player's count back).
    pub(super) fn held_bonemeal(
        &mut self,
        pos: BlockPos,
        stack: &ItemStack,
    ) -> (BonemealAsk, ItemStack) {
        let mut held = stack.clone();
        let ask = self.bonemeal(pos, true, &mut held);
        if held != *stack {
            if self.creative {
                held.count = stack.count;
            }
            *self.held_mut() = (held.count > 0).then(|| held.clone());
        }
        (ask, held)
    }
    /// `BoneMealItem.useOn` for the targeted block.
    pub(super) fn use_bone_meal(&mut self, stack: &ItemStack) -> Result<bool> {
        if &*stack.item != "minecraft:bone_meal" {
            return Ok(false);
        }
        let Some(hit) = self.pick() else {
            return Ok(false);
        };
        let face = match hit.face {
            [0, 1, 0] => Direction::Up,
            [0, -1, 0] => Direction::Down,
            [0, 0, -1] => Direction::North,
            [0, 0, 1] => Direction::South,
            [-1, 0, 0] => Direction::West,
            _ => Direction::East,
        };
        let pos = BlockPos::new(hit.pos[0], hit.pos[1], hit.pos[2]);
        let (ask, held) = self.held_bonemeal(pos, stack);
        let used = self.with_level(|b, level, ticks| {
            b.use_bone_meal(level, ticks, pos, face, ask.crop, ask.check)
        });
        // A canceled `BonemealEvent` that succeeded uses none of the meal.
        let consumed = used && ask.crop != Some(true);
        // BoneMealItem.useOn checks use effects after shrinking, even in
        // creative: an emptied stack exposes no components.
        if used && held.count > u32::from(consumed) {
            self.use_vibration(&held, "minecraft:item_interact_finish");
        }
        self.process_level_events()?;
        if used {
            self.swing_arm();
            // ItemStack.useOn: an item interaction counts as a use.
            self.award_stat("used", &stack.item, 1);
            if consumed {
                self.consume_held();
            }
        }
        Ok(used)
    }
    /// `ShearsItem.useOn` on a growing plant's head below its top age (kelp,
    /// weeping and twisting vines, cave vines): the head goes to
    /// `GrowingPlantHeadBlock.getMaxAgeState` (age 25) with
    /// `block.growing_plant.crop`, the level hears a `block_change`, and the
    /// shears wear by one. True when it cropped (SUCCESS).
    pub(super) fn shears_crop(&mut self, pos: [i32; 3], stack: &ItemStack) -> Result<bool> {
        if &*stack.item != "minecraft:shears" {
            return Ok(false);
        }
        let state = self.world.block(pos[0], pos[1], pos[2]);
        let b = self.res.behaviours();
        // A head grows and carries `AGE_25`; the plant's body below it does not.
        if !b.data(state).is(Class::GrowingPlantHead) {
            return Ok(false);
        }
        // `GrowingPlantHeadBlock.isMaxAge`: the property's top value.
        if b.table.int(state, b.props.age) == 25 {
            return Ok(false);
        }
        // `GrowingPlantHeadBlock.getMaxAgeState`.
        let max_age = b.table.set_int(state, b.props.age, 25);
        self.audio.play(
            "minecraft:block.growing_plant.crop",
            Some([
                f64::from(pos[0]) + 0.5,
                f64::from(pos[1]) + 0.5,
                f64::from(pos[2]) + 0.5,
            ]),
            1.0,
            1.0,
        );
        self.level_set(pos, max_age)?;
        self.post_block_game_event(
            "minecraft:block_change",
            pos,
            self.sculk_actor(),
            Some(max_age),
        );
        self.trigger_block("minecraft:item_used_on_block", pos, stack);
        self.damage_held(1);
        // ItemStack.useOn: an item interaction counts as a use.
        self.award_stat("used", &stack.item, 1);
        self.swing_arm();
        Ok(true)
    }
}

/// The feature registry over `overrides`: the world's data packs' and the
/// mods' worldgen entries, which a sapling's or a mod's feature may be one of.
/// `Ok(None)` when the bundle has no features.
fn build_live_features(
    resources: &std::path::Path,
    registry: &'static horizon_world::registry::BlockRegistry,
    source: &horizon_assets::resource_source::ResourceSource,
    overrides: &horizon_world::worldgen::overrides::WorldgenOverrides,
) -> std::result::Result<Option<LiveFeatures>, String> {
    let data =
        vanillagen::shared_data_from(&resources.join("worldgen"), overrides, registry, source)
            .map_err(|e| e.to_string())?;
    LiveFeatures::new(&data).map_err(|e| e.to_string())
}

/// The last bundle built, so a world opened with the same data packs (the
/// usual re-open) reuses it: the resources folder, the overrides it was built
/// from, and the features.
type Built = (
    std::path::PathBuf,
    horizon_world::worldgen::overrides::WorldgenOverrides,
    Arc<LiveFeatures>,
);
static LAST_BUILT: std::sync::Mutex<Option<Built>> = std::sync::Mutex::new(None);

/// The feature registry for a world with `overrides`: the cached one when the
/// last build had the same ones, else a fresh build (which is then cached).
fn live_features_for(
    options: &super::Options,
    pack: &super::PackResources,
    overrides: &horizon_world::worldgen::overrides::WorldgenOverrides,
) -> std::result::Result<Option<Arc<LiveFeatures>>, String> {
    let mut last = LAST_BUILT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((dir, built_from, features)) = last.as_ref()
        && *dir == options.resources
        && built_from == overrides
    {
        return Ok(Some(features.clone()));
    }
    let built = build_live_features(
        &options.resources,
        pack.assets.registry,
        &pack.data_changes,
        overrides,
    )?
    .map(Arc::new);
    if let Some(features) = &built {
        *last = Some((
            options.resources.clone(),
            overrides.clone(),
            features.clone(),
        ));
    }
    Ok(built)
}

/// Install the registry for the world being opened, replacing the previous
/// world's. `overrides` are the world's: with the plain bundle only, a data
/// pack's configured feature (a mod sapling's tree) is unknown here and its
/// growth is dropped. Shared by world opening and fixture setup.
pub(super) fn install_live_features(
    res: &super::Resources,
    pack: &super::PackResources,
    options: &super::Options,
    overrides: &horizon_world::worldgen::overrides::WorldgenOverrides,
) {
    let started = std::time::Instant::now();
    match live_features_for(options, pack, overrides) {
        Ok(Some(features)) => {
            res.behaviours().set_live_features(features);
            log::info!("Horizon: live features ready in {:?}", started.elapsed());
        }
        Ok(None) => {
            res.behaviours().clear_live_features();
            log::warn!("Horizon: the worldgen bundle has no features; saplings will not grow")
        }
        Err(e) => {
            res.behaviours().clear_live_features();
            log::warn!("Horizon: live features unavailable: {e}")
        }
    }
}

#[cfg(test)]
mod tests {
    
    
    
    
    






}
