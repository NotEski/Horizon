#![cfg(test)]
//! `ItemPart::damage_item` on the wear of a player's held tool, and the part the tests of the other wear
//! paths (the dispenser, the shield, the mace) share. Each installs process-wide parts: run alone with the
//! prepared resources.
use super::*;
use mod_api::{DamageItemEvent, Flow, Hooks, ItemPart, ModEntry, Registrar, RegistrationContext};
use std::sync::{Arc, Mutex};

/// What the part of an item does to the wear it is asked about.
#[derive(Clone, Copy)]
pub(in crate::game) enum Rule {
    /// Half the points, rounded down.
    Halve,
    /// This many times the points.
    Times(i32),
    /// No wear at all.
    Cancel,
}

/// The part of one item: it applies its `rule` and records the points it was asked about.
#[derive(Clone)]
pub(in crate::game) struct Wear {
    item: &'static str,
    pub(in crate::game) rule: Arc<Mutex<Rule>>,
    pub(in crate::game) asked: Arc<Mutex<Vec<i32>>>,
    /// The entity id each wear named (`event.entity`).
    worn_by: Arc<Mutex<Vec<Option<u32>>>>,
}

#[mod_api::horizon_part]
impl ItemPart for Wear {
    fn damage_item(
        &self,
        _: &mut dyn mod_api::ServerHost,
        event: &mut DamageItemEvent<'_>,
    ) -> Flow {
        self.asked.lock().unwrap().push(event.amount);
        let entity = event.entity.map(mod_api::LivingRef::id);
        self.worn_by.lock().unwrap().push(entity);
        match *self.rule.lock().unwrap() {
            Rule::Halve => event.amount /= 2,
            Rule::Times(factor) => event.amount *= factor,
            Rule::Cancel => return Flow::Cancel,
        }
        Flow::Continue
    }
}

struct Mod(Wear);
#[mod_api::__subscriptions]
impl Hooks for Mod {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        let key = r.item_key(self.0.item);
        r.item_part(key, self.0.clone());
    }
}

impl Wear {
    /// The points asked about since the last call.
    pub(in crate::game) fn take_asked(&self) -> Vec<i32> {
        std::mem::take(&mut *self.asked.lock().unwrap())
    }
    pub(in crate::game) fn set(&self, rule: Rule) {
        *self.rule.lock().unwrap() = rule;
    }
}

/// Runs `test` on a serving game whose `item` has a part, starting with `rule`.
pub(in crate::game) fn with_wear_part(
    item: &'static str,
    rule: Rule,
    test: impl FnOnce(&mut Game<'_>, &Wear),
) {
    let wear = Wear {
        item,
        rule: Arc::new(Mutex::new(rule)),
        asked: Arc::default(),
        worn_by: Arc::default(),
    };
    let mods: mod_api::Mods = vec![ModEntry::new("wear", Box::new(Mod(wear.clone())))].into();
    mod_platform::testing::with_mods(mods.clone(), || {
        crate::game::api_values::install_parts(&mods).unwrap();
        crate::game::native_entity_refs::tests::with_game(|game| test(game, &wear));
    });
}

