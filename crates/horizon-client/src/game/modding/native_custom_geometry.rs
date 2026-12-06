//! The typed submission surface; renderer storage is never exposed to mods.
use super::Game;
use super::mods;
use glam::{DVec3, Mat4, Vec3};
use horizon_client::block_entity_render;
use horizon_client::mesher::Vertex;
use horizon_client::screen_effects::{CameraQuads, sampling};
use horizon_client::text::Text;
use horizon_client::world_geometry::{self, ModelBatch, WorldGeometry};
use horizon_client::world_primitives::{MAX_BEAM_HEIGHT, text_unit};
use mod_api::{
    DrawError, InstanceError, ModelInstance, ModelRef, PipelineDrawError, PipelineQuad,
    RenderLevelStage, RenderPipelineRef, WorldBeam, WorldDrawUsage, WorldLine, WorldQuad,
    WorldText,
};

impl Game<'_> {
    /// A camera-space quad in solid `argb`, of the atlas's white texel.
    pub(super) fn native_camera_quad(
        &self,
        draw: &mut CameraQuads,
        corners: [[f32; 3]; 4],
        argb: u32,
    ) -> bool {
        self.native_camera_sprite(draw, "horizon/white", corners, [[0.5; 2]; 4], argb)
    }
    /// A camera-space quad of sprite `name`, sampled as `ScreenEffects::build` samples it; false
    /// for an unknown sprite or a coordinate that is not finite.
    pub(super) fn native_camera_sprite(
        &self,
        draw: &mut CameraQuads,
        name: &str,
        corners: [[f32; 3]; 4],
        uv: [[f32; 2]; 4],
        argb: u32,
    ) -> bool {
        let Some(r) = self.gui.atlas.sprites.get(name) else {
            return false;
        };
        let flags = self.gui.atlas.flags.get(name).copied();
        let sampling = flags.map_or(0, sampling);
        draw.push(corners, uv, [r.u0, r.v0, r.u1, r.v1], argb, sampling)
    }
    /// `DebugRenderer.refreshRendererList`: the active renderers are replaced by those the mods
    /// push now whose entries are on. Runs at start, at login and when the selection changes.
    pub(in crate::game) fn refresh_debug_renderers(&mut self) {
        let renderers = mods::debug_renderers(self.options.execution_role);
        let reduced = self.reduced_debug_info();
        self.debug_renderers = self
            .debug_entries
            .active_renderers(renderers, self.debug, reduced);
    }
    /// `DebugRenderer.emitGizmos`'s first half: a selection the list has not seen refreshes it.
    fn follow_debug_selection(&mut self) {
        let version = self.debug_entries.enabled_version();
        if self.debug_renderers_version != Some(version) {
            self.debug_renderers_version = Some(version);
            self.refresh_debug_renderers();
        }
    }
    /// One view's geometry, the last view's gone first. `title` views draw no world: the
    /// title and connect screens have no mod geometry, so none outlives leaving a world.
    pub(super) fn fill_world_geometry(
        &mut self,
        title: bool,
        camera: [f64; 3],
        view: Mat4,
        alpha: f64,
        draw: &mut WorldGeometry,
        entities: &mut Vec<Vertex>,
    ) {
        let white = self.gui.atlas.sprites["horizon/white"];
        draw.reset(
            camera,
            view,
            [(white.u0 + white.u1) * 0.5, (white.v0 + white.v1) * 0.5],
        );
        if title {
            return;
        }
        draw.set_model_cut(entities.len() as u32);
        // Seconds of game time, wrapping every hour (72,000 ticks) so f32 keeps sub-tick steps.
        draw.set_time(((self.world.game_time.rem_euclid(72_000) as f64 + alpha) / 20.0) as f32);
        let view = mod_api::WorldRenderView::new(camera, alpha as f32, self.world.game_time);
        // RenderLevelStageEvent's stages in frame order, so each one's output follows the
        // last's; custom geometry and the debug renderers draw with the last, AfterLevel.
        let (last, earlier) = RenderLevelStage::ALL.split_last().expect("stages");
        for &stage in earlier {
            draw.begin_stage(stage);
            self.native_render_level_stage(stage, &view, draw);
        }
        draw.begin_stage(*last);
        self.native_submit_custom_geometry(&view, draw);
        self.follow_debug_selection();
        for id in &self.debug_renderers {
            self.native_debug_renderer_draw(id, &view, draw);
        }
        self.native_render_level_stage(*last, &view, draw);
        self.commit_model_instances(draw, DVec3::from(camera), entities);
    }
    /// Submit unlit ARGB world lines atomically. Invalid coordinates or widths,
    /// or a batch exceeding the view's fixed capacity, leave the batch unchanged.
    pub(super) fn native_world_draw_lines(
        &self,
        draw: &mut WorldGeometry,
        lines: &[WorldLine],
    ) -> Result<(), DrawError> {
        draw.lines(lines)
    }
    /// Submit unlit, alpha-blended world quads atomically, using the white atlas texel.
    pub(super) fn native_world_draw_quads(
        &self,
        draw: &mut WorldGeometry,
        quads: &[WorldQuad],
    ) -> Result<(), DrawError> {
        draw.quads(quads)
    }
    /// A beacon's beam, as `BeaconRenderer.submitBeaconBeam` draws one at this view's game
    /// time: its colour's alpha scales the beacon's own (the core's 255, the glow's 32).
    pub(super) fn native_world_draw_beam(
        &self,
        draw: &mut WorldGeometry,
        beam: &WorldBeam,
    ) -> Result<(), DrawError> {
        // `beam` draws around the block's centre, half a block in from its corner.
        let corner =
            DVec3::from(beam.base) - DVec3::from(draw.camera()) - DVec3::new(0.5, 0.0, 0.5);
        if !corner.is_finite() || !corner.as_vec3().is_finite() {
            return Err(DrawError::NonFinite);
        }
        // BeaconRenderer's animation time: game time mod 40 plus the partial tick.
        let time = (draw.time() * 20.0).rem_euclid(40.0);
        let mut quads = Vec::new();
        block_entity_render::beam(
            Mat4::from_translation(corner.as_vec3()),
            block_entity_render::BeamShape {
                scale: 1.0,
                time,
                start: 0,
                height: beam.height.min(MAX_BEAM_HEIGHT) as i32,
                color: beam.color & 0xFF_FFFF,
                solid_radius: 0.2,
                glow_radius: 0.25,
            },
            self.gui.atlas.sprites["entity/beacon/beacon_beam"],
            &mut quads,
        );
        for v in &mut quads {
            let alpha = (v.color >> 24) * (beam.color >> 24) / 255;
            v.color = alpha << 24 | v.color & 0xFF_FFFF;
        }
        draw.atlas_quads(beam.depth, &quads)
    }
    /// A line of text facing the camera, laid out and drawn as a name tag's.
    pub(super) fn native_world_draw_text(
        &self,
        draw: &mut WorldGeometry,
        text: &WorldText,
    ) -> Result<(), DrawError> {
        let offset = DVec3::from(text.at) - DVec3::from(draw.camera());
        if !offset.is_finite() || !offset.as_vec3().is_finite() || !text.scale.is_finite() {
            return Err(DrawError::NonFinite);
        }
        if text.scale <= 0.0 {
            return Err(DrawError::InvalidWidth);
        }
        let unit = text_unit(text.scale, text.scale_with_distance, offset.length());
        // A huge scale far away overflows.
        if !unit.is_finite() {
            return Err(DrawError::NonFinite);
        }
        // A line of text is 9 font pixels tall, hung below its anchor: lift it by half.
        let line = [(
            Text::colored(text.text.as_str(), text.color & 0xFF_FFFF),
            f64::from(unit * 4.5),
        )];
        let mut quads = Vec::new();
        let patches = self.name_tag_quads(
            offset,
            &line,
            text.color >> 24,
            text.background,
            0,
            0,
            unit,
            &mut quads,
        );
        // Glyphs new to the atlas upload with this frame (`Game::text_patches`), drawn or not: the
        // glyph cache already counts them as uploaded.
        self.text_patches.borrow_mut().extend(patches);
        draw.atlas_quads(text.depth, &quads)
    }
    /// Submit quads drawn by a mod pipeline atomically: the handle is checked against the
    /// published pipelines once, then the batch is validated and queued or refused whole.
    pub(super) fn native_world_draw_pipeline_quads(
        &self,
        draw: &mut WorldGeometry,
        pipeline: RenderPipelineRef,
        quads: &[PipelineQuad],
    ) -> Result<(), PipelineDrawError> {
        let slot = self
            .pack
            .render
            .mod_pipelines
            .slot(pipeline)
            .map_err(PipelineDrawError::Pipeline)?;
        draw.pipeline_quads(slot, quads)
    }
    /// Queued counts and fixed capacities, shared by both depth modes and all listeners.
    /// Capacity is allocated during setup, never grown during submission.
    pub(super) fn native_world_draw_usage(&self, draw: &WorldGeometry) -> WorldDrawUsage {
        draw.usage()
    }
    /// Resolve `model` once and accept every copy, or leave the view unchanged.
    pub(super) fn native_world_draw_model_instances(
        &self,
        draw: &mut WorldGeometry,
        model: ModelRef,
        instances: &[ModelInstance],
    ) -> Result<(), InstanceError> {
        if instances.len() > 16_384 {
            return Err(InstanceError::CapacityExceeded);
        }
        horizon_client::world_geometry::validate_instances(instances)?;
        self.prepared_model_draws
            .borrow_mut()
            .reserve(instances.len().min(16_384));
        self.draw_validated_model_instances(draw, model, instances)
    }
    pub(super) fn draw_validated_model_instances(
        &self,
        draw: &mut WorldGeometry,
        model: ModelRef,
        instances: &[ModelInstance],
    ) -> Result<(), InstanceError> {
        self.draw_cached_model_instances(draw, model, instances, None)
    }
    pub(super) fn draw_cached_model_instances(
        &self,
        draw: &mut WorldGeometry,
        model: ModelRef,
        instances: &[ModelInstance],
        cached: Option<&[horizon_client::gfx::PreparedModelInstance]>,
    ) -> Result<(), InstanceError> {
        use mod_api::__private::game::Fields;
        let fields = model.fields();
        if fields.generation != self.standalone_geometry.generation() {
            return Err(InstanceError::Model(mod_api::ModelError::StaleModel));
        }
        let slot = self
            .standalone_geometry
            .instance_slot(fields.slot)
            .ok_or(InstanceError::Model(mod_api::ModelError::UnknownModel))?;
        let uploaded = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.prepared_generation());
        #[cfg(test)]
        let uploaded = uploaded.or_else(horizon_client::gfx::test_prepared_generation);
        let gpu = super::native_block_entity_draw::prepared_route(
            self.pack_ids.is_some(),
            !self.native_shaders.picked.is_empty(),
            uploaded,
            fields.generation,
        );
        let mut staged = self.prepared_model_draws.borrow_mut();
        let start = staged.len();
        let mut gpu_left = if gpu {
            self.prepared_copy_room(start as u64, instances.len())
                .unwrap_or(0)
                .min(staged.capacity() - start)
        } else {
            0
        };
        let cut = draw.model_cut();
        let camera = DVec3::from(draw.camera());
        let mut builder = horizon_client::gfx::PreparedInstanceBuilder::default();
        let result = draw.submit_validated_model(
            ModelBatch {
                slot: fields.slot,
                generation: fields.generation,
                translucent: slot.translucent,
                bounds: slot.bounds,
            },
            instances,
            self.view_frustum.as_ref(),
            |index, copy| {
                if copy.overlay != 0 || gpu_left == 0 {
                    return false;
                }
                gpu_left -= 1;
                let instance = if let Some(records) = cached {
                    let mut record = records[index];
                    let delta = (DVec3::from(copy.origin) - camera).as_vec3();
                    for axis in 0..3 {
                        record.model[3][axis] += delta[axis];
                    }
                    record
                } else {
                    let mut instance = builder.instance(
                        world_geometry::row_major_3x4(copy.transform),
                        DVec3::from(copy.origin),
                        camera,
                        super::native_block_entity_draw::prepared_tint(copy.tint),
                        copy.light,
                    );
                    instance.tint[3] = (copy.tint >> 24) as f32 / 255.0;
                    instance
                };
                staged.push(horizon_client::gfx::PreparedModelDraw {
                    cpu_vertices: cut,
                    generation: copy.generation,
                    slot: copy.slot,
                    instance,
                });
                true
            },
        );
        if result.is_err() {
            staged.truncate(start);
        }
        result
    }
    /// Bake copies the instance route could not take onto the entity stream, where a pack
    /// draws them as block entities (`mark_model_copies`), one run per overlay.
    pub(super) fn commit_model_instances(
        &mut self,
        draw: &mut WorldGeometry,
        camera: DVec3,
        entities: &mut Vec<Vertex>,
    ) {
        let mut run_overlay = None;
        for index in 0..draw.copy_count() {
            let copy = draw.copy(index);
            let Some(faces) = self.standalone_geometry.faces(copy.slot) else {
                continue;
            };
            let start = entities.len();
            if run_overlay != Some(copy.overlay) {
                run_overlay = Some(copy.overlay);
                self.mark_model_copies(start);
            }
            super::minecarts::emit_model_faces(
                faces.iter().copied().map(|face| (face, copy.light)),
                world_geometry::row_major_3x4(copy.transform),
                true,
                |index| (index >= 0).then_some(copy.tint & 0xFF_FFFF),
                entities,
            );
            let shift = (DVec3::from(copy.origin) - camera).as_vec3();
            let (quads, _) = entities[start..].as_chunks_mut::<4>();
            for quad in quads {
                for vertex in quad.iter_mut() {
                    vertex.pos = (Vec3::from(vertex.pos) + shift).to_array();
                    vertex.layer = copy.overlay;
                }
            }
            super::minecarts::scale_tint_alpha(&mut entities[start..], faces, copy.tint);
        }
        draw.clear_copies();
    }
}
#[cfg(test)]
mod tests {
    
    
    
    
    
    
    










}
