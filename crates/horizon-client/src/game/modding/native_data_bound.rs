//! The notices a side's freshly bound data gives mods, in NeoForge's order.
use super::Game;

impl Game<'_> {
    /// Items' default components are bound (`DefaultDataComponentsBoundEvent`), then the
    /// tags (`TagsUpdatedEvent`), both for `cause`.
    pub(in crate::game) fn announce_data_bound(&mut self, cause: mod_api::TagsUpdateCause) {
        self.native_default_components_bound(cause);
        self.native_tags_updated(cause);
    }
}

#[cfg(test)]
mod tests {
    
    
    
    




}
