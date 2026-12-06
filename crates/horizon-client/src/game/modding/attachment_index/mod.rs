//! Per-dimension attachment indexes, retained independently of level swaps.

use super::{Dim, Game};
use horizon_mod_runtime::attachments::{
    AttachmentLifetime, Holder, index::AttachmentIndex, observer::IndexedAttachmentObserver,
};
use mod_api::{AttachmentHolder, ChunkRef};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

pub(super) type Indexes = HashMap<Dim, Arc<Mutex<AttachmentIndex<AttachmentHolder>>>>;

mod players;


impl Game<'_> {
    pub(in crate::game) fn attachment_query(
        &self,
        namespace: &str,
        name: &str,
    ) -> mod_api::AttachmentBatch {
        let Some(index) = self.attachment_indexes.get(&self.dim) else {
            return horizon_mod_runtime::attachments::AttachmentBatch::empty().into();
        };
        let rows = index.lock().unwrap().snapshot_named(namespace, name);
        horizon_mod_runtime::attachments::AttachmentBatch::new(rows).into()
    }

    pub(in crate::game) fn attachment_validate_write(
        &self,
        token: mod_api::AttachmentWriteToken,
    ) -> Result<(), mod_api::AttachmentRowError> {
        let index = self
            .attachment_indexes
            .get(&self.dim)
            .ok_or(mod_api::AttachmentRowError::StaleHolder)?;
        token.validate(&index.lock().unwrap())
    }

    /// Publish saved contents only when an authoritative entity owns their lifetime.
    pub(super) fn bind_saved_entity_attachments(&mut self, id: u32, slot: &mut AttachmentLifetime) {
        if !self.native_authoritative() {
            return;
        }
        let Some(level) = self.level(self.dim.id()) else {
            return;
        };
        let Some(map) = self
            .entity_attachments
            .get_mut(&id)
            .filter(|map| map.has_index_entries())
        else {
            return;
        };
        let index = self.attachment_indexes.entry(self.dim).or_default();
        slot.bind(
            map,
            index,
            AttachmentHolder::Entity(mod_api::EntityRef::new(level.epoch(), id)),
        );
    }

    /// Publish the dimension's saved maps before listeners observe its load.
    pub(super) fn bind_dimension_attachments(&mut self, dim: Dim) {
        let Some(level) = self.level(dim.id()) else {
            return;
        };
        let index = self.attachment_indexes.entry(dim).or_default();
        self.world
            .attachments
            .bind_index(index, AttachmentHolder::Level(level));
        self.world
            .chunks
            .observe_attachments(Arc::new(IndexedAttachmentObserver::new(
                index,
                move |holder| match holder {
                    Holder::Chunk(pos) => Some(AttachmentHolder::Chunk(ChunkRef::new(level, pos))),
                    _ => None,
                },
            )));
        self.world
            .block_entities
            .observe_attachments(Arc::new(IndexedAttachmentObserver::new(
                index,
                move |identity: horizon_client::block_entities::BlockEntityIdentity| {
                    Some(AttachmentHolder::BlockEntity(
                        mod_api::__private::game::block_entity_ref(
                            level,
                            identity.position,
                            identity.generation,
                        ),
                    ))
                },
            )));
    }
}


#[cfg(test)]
mod tests {
    
    
    

}
