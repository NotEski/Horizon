//! Registered effect metadata reads.
use super::Game;

impl Game<'_> {
    pub(super) fn effect_category(
        &self,
        key: mod_api::EffectKey,
    ) -> Option<mod_api::EffectCategory> {
        let index = mod_api::__private::effect_index(key)?;
        let definition = horizon_client_core::potions::effect_by_index(index)?;
        Some(match definition.category {
            horizon_client_core::potions::Category::Beneficial => {
                mod_api::EffectCategory::Beneficial
            }
            horizon_client_core::potions::Category::Harmful => mod_api::EffectCategory::Harmful,
            horizon_client_core::potions::Category::Neutral => mod_api::EffectCategory::Neutral,
        })
    }
}

#[cfg(test)]
mod tests {
    
    

}
