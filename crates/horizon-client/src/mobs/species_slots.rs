//! The slots of a mob loop's snapshot by species, so a search for one species reads its few
//! entries instead of every entry near it (vanilla's `getEntitiesOfClass` reads per class).
use super::{Seen, Species};

/// Slots of the snapshot grouped by species, ascending within each.
#[derive(Default)]
pub struct SpeciesSlots {
    order: Vec<u32>,
    starts: Vec<u32>,
}

impl SpeciesSlots {
    /// Counting sort of the snapshot's slots by species.
    pub fn new(snapshot: &[Seen]) -> Self {
        let kinds = snapshot
            .iter()
            .map(|s| s.species as usize + 1)
            .max()
            .unwrap_or(0);
        let mut starts = vec![0u32; kinds + 1];
        for s in snapshot {
            starts[s.species as usize + 1] += 1;
        }
        for i in 0..kinds {
            starts[i + 1] += starts[i];
        }
        let mut next = starts.clone();
        let mut order = vec![0u32; snapshot.len()];
        for (slot, s) in snapshot.iter().enumerate() {
            let at = &mut next[s.species as usize];
            order[*at as usize] = slot as u32;
            *at += 1;
        }
        Self { order, starts }
    }
    /// The slots holding `species`, ascending.
    #[inline]
    pub fn of(&self, species: Species) -> &[u32] {
        let i = species as usize;
        match (self.starts.get(i), self.starts.get(i + 1)) {
            (Some(&a), Some(&b)) => &self.order[a as usize..b as usize],
            _ => &[],
        }
    }
}

#[cfg(test)]
mod tests {}
