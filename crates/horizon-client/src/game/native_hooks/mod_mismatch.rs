use super::*;
use horizon_client::save::level_mods;

impl Game<'_> {
    /// Dispatch the saved list at the earliest Game Host boundary on either side.
    /// Each resolution keeps its first resolving listener across dispatch.
    pub(in crate::game) fn native_mod_mismatch(
        &mut self,
        mismatches: &[mod_api::ModMismatch],
        resolved: &mut Vec<mod_api::ModMismatchResolution>,
    ) {
        self.fire_mod_mismatch(mismatches, resolved);
    }

    /// Before the world in `dir` opens: the saved mods whose content opening it would lose
    /// (`level_mods::missing`) that no `mod_mismatch` listener resolves. Only when one is missing
    /// do the mods hear the differences here, before the world opens; the open then uses this
    /// answer instead of asking again (`check_mod_mismatch`). Reads only: nothing in `dir` changes.
    pub(in crate::game) fn ask_missing_mods(
        &mut self,
        dir: &std::path::Path,
    ) -> Vec<level_mods::MissingMod> {
        let loaded = level_mods::Loaded::now();
        let missing = level_mods::missing_in(dir, &loaded);
        if missing.is_empty() {
            return missing;
        }
        // Without a saved mod list the hook does not fire (block namespaces alone), but the
        // answer is still kept, for the player's choice to attach to.
        let mismatches = level_mods::mismatches_in(dir, &loaded);
        let mut resolved = Vec::new();
        if let Some(mismatches) = &mismatches {
            self.native_mod_mismatch(mismatches, &mut resolved);
        }
        let mismatches = mismatches.unwrap_or_default();
        let missing = level_mods::unresolved(missing, &resolved);
        level_mods::remember_answer(dir, mismatches, resolved);
        missing
    }

    /// A server opened a world: its saved code and content mods against the loaded ones.
    /// The mods hear the differences once (before the open, when a mod was missing and the
    /// open asked first: `ask_missing_mods`), and each one nobody resolved is a warning.
    pub(in crate::game) fn check_mod_mismatch(&mut self) {
        let (mismatches, resolved) = match level_mods::take_answer(&self.save.root) {
            Some(answer) => answer,
            None => {
                if self.level.saved_mods.is_none() {
                    return;
                }
                let mismatches = self.level.mod_mismatches(&level_mods::Loaded::now().mods());
                let mut resolved = Vec::new();
                self.native_mod_mismatch(&mismatches, &mut resolved);
                (mismatches, resolved)
            }
        };
        let shown = |version: &str| -> String {
            if version.is_empty() {
                "an unknown version".to_owned()
            } else {
                version.to_owned()
            }
        };
        let mut ordered: Vec<_> = mismatches.iter().collect();
        ordered.sort_by(|a, b| a.mod_id.cmp(&b.mod_id));
        for mismatch in ordered {
            let current = mismatch
                .current_version
                .as_deref()
                .map_or_else(|| "missing".to_owned(), shown);
            if let Some(resolution) = resolved.iter().find(|r| r.mod_id == mismatch.mod_id) {
                log::debug!(
                    "Horizon: mod {} was {}, now {}; resolved by {} ({})",
                    mismatch.mod_id,
                    shown(&mismatch.saved_version),
                    current,
                    resolution.resolver,
                    if resolution.resolver == mismatch.mod_id {
                        "self"
                    } else {
                        "other mod"
                    }
                );
            } else {
                log::warn!(
                    "Horizon: mod {} was {} when the world was saved, now {}",
                    mismatch.mod_id,
                    shown(&mismatch.saved_version),
                    current
                );
            }
        }
        if mismatches
            .iter()
            .any(|m| !resolved.iter().any(|r| r.mod_id == m.mod_id))
        {
            log::warn!("Horizon: changed mods may cause the world to work incorrectly");
        }
        if mismatches
            .iter()
            .any(|m| resolved.iter().any(|r| r.mod_id == m.mod_id))
        {
            log::debug!("Horizon: changed mods may cause the world to work incorrectly");
        }
    }
}

#[cfg(test)]
mod tests {
    
    
    

}
