//! Resource reads for native mods through the game's selected pack stacks.
use super::Game;
use horizon_assets::resource_source::read_winning_resource;
use mod_api::{Identifier, PackType};

impl Game<'_> {
    /// The winning bytes of `identifier` in `pack_type`'s stack. Client
    /// resources are already resolved into `PackResources::source` by
    /// `packs::resources` (filters and overrides included); server data is
    /// resolved here in vanilla's priority order: the selected world packs
    /// (later overrides earlier), then the mods' content root, then the game's
    /// own data unless `minecraft:vanilla` is disabled.
    pub(in crate::game) fn resource(
        &self,
        pack_type: PackType,
        identifier: &Identifier,
    ) -> Option<Vec<u8>> {
        let (top, sources) = if pack_type == PackType::ClientResources {
            // A server has no client resource stack to read; only a client
            // selects the asset packs this asks about.
            if !self.options.execution_role.is_client() {
                return None;
            }
            ("assets", vec![&self.pack.source])
        } else {
            let mut sources = Vec::new();
            if !self.cmds.vanilla_disabled {
                sources.push(&self.pack.data_source);
            }
            sources.push(&self.pack.data_changes);
            if self.options.execution_role.is_logical_server() {
                sources.extend(self.fns.pack_sources().rev());
            }
            ("data", sources)
        };
        let name = format!("{top}/{}/{}", identifier.namespace(), identifier.path());
        read_winning_resource(&sources, &name, mod_api::MAX_RESOURCE_BYTES)
    }
}

#[cfg(test)]
mod tests {
    

}
