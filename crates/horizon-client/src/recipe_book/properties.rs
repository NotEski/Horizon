//! Authoritative server recipe properties, replaced as one resource generation.
use horizon_protocol::packets::recipes::{HolderSet, SlotDisplay, UpdateRecipes};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// The client's current server generation. None is distinct from an empty
/// generation: before the first packet local preload data may be used, but
/// after an empty replacement no previous set may survive.
#[derive(Default)]
pub struct ServerRecipeProperties {
    pub sets: Option<Arc<HashMap<String, HashSet<i32>>>>,
    pub stonecutter: Arc<[(HolderSet, SlotDisplay)]>,
    /// `stonecutter` resolved with the connection's names and tags, which a
    /// remote client's stonecutter lists instead of its own recipes. None on
    /// a client of its own world, or before the first packet.
    pub stonecutting: Option<Arc<[crate::stations::Stonecutting]>>,
}
impl ServerRecipeProperties {
    /// Replace, never merge, including on data-pack reload.
    pub fn replace(&mut self, packet: UpdateRecipes) {
        self.sets = Some(Arc::new(
            packet
                .properties
                .into_iter()
                .map(|(key, items)| (key, items.into_iter().collect()))
                .collect(),
        ));
        self.stonecutter = packet.stonecutter.into();
    }
    /// The stonecutter's table from `stonecutter` (`PacketNames::stonecutting`),
    /// once the server's tags have arrived as well (`tags_arrived`): a tag the
    /// choices name has its items only then. None before either.
    pub fn stonecutting_table(
        &self,
        tags_arrived: bool,
        names: &super::PacketNames,
        stack: &dyn Fn(&horizon_protocol::item::Stack) -> Option<crate::items::ItemStack>,
    ) -> Option<Arc<[crate::stations::Stonecutting]>> {
        (self.sets.is_some() && tags_arrived)
            .then(|| names.stonecutting(&self.stonecutter, stack).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reload_replaces_sets_and_choices_without_mutating_captured_generation() {
        let mut state = ServerRecipeProperties::default();
        assert!(state.sets.is_none());
        state.replace(UpdateRecipes {
            properties: vec![("mod:input".into(), vec![4, 7, 4])],
            stonecutter: vec![(HolderSet::Items(vec![4]), SlotDisplay::Empty)],
        });
        let captured = state.sets.clone().unwrap();
        assert_eq!(captured["mod:input"], HashSet::from([4, 7]));
        state.replace(UpdateRecipes::default());
        assert!(state.sets.as_ref().unwrap().is_empty());
        assert!(state.stonecutter.is_empty());
        assert!(captured["mod:input"].contains(&7));
    }
}
