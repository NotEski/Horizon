// game-module-visibility: pub
//! Mod block entities drawn on the client: `native_block_entity_submit`
//! (vanilla's `BlockEntityRenderer.submit`) gets a [`BlockEntityDraw`], whose
//! pose stack (`PoseStack`) places what the helpers here add to the entity
//! batch, as vanilla's block entity renderers draw.
pub use mod_api::game::CubeFace;

use super::{Dim, Game};
use glam::{DVec3, Mat4, Quat, Vec3};
use horizon_assets::{
    bake::{bake_flat_face, default_uv},
    item_model::DisplayContext,
    model::{Direction, Material},
};
use horizon_client::{
    block_entity_render::{TEXT_OVER_OUTLINE, diffuse, diffuse_lights, vertex_light},
    containers::{BlockEntity, ModRevision},
    fast_hash::FxHashMap,
    gfx::Cull,
    hud::Rect,
    items::ItemStack,
    mesher::Vertex,
    mobs::model_layers,
    text::Text,
};
use horizon_world::registry::BlockStateId;
#[cfg(test)]
#[cfg_attr(test, allow(unused_imports))]
use mod_api::prelude::*;
use mod_api::{Identifier, ModelError, ModelPart, ModelRef};

/// Atlas-resolved standalone geometry, indexed by model slot and resource generation.
pub(super) struct StandaloneGeometry {
    generation: u64,
    slots: Vec<Option<Vec<super::minecarts::PreparedModelFace>>>,
    translucent: Vec<bool>,
    bounds: Vec<[[f32; 3]; 2]>,
}

/// Whether a resolved slot can take instances, and the local box used to cull copies.
pub(super) struct InstanceSlot {
    pub translucent: bool,
    pub bounds: [[f32; 3]; 2],
}

fn face_bounds(faces: &[super::minecarts::PreparedModelFace]) -> [[f32; 3]; 2] {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for face in faces {
        for pos in face.positions() {
            for axis in 0..3 {
                min[axis] = min[axis].min(pos[axis]);
                max[axis] = max[axis].max(pos[axis]);
            }
        }
    }
    if min[0].is_finite() {
        [min, max]
    } else {
        [[0.0; 3], [0.0; 3]]
    }
}

impl StandaloneGeometry {
    pub(super) fn new(pack: &super::PackResources, gui: &super::UiResources) -> Self {
        let catalog = &pack.render.model_catalog;
        let mut slots = Vec::new();
        let mut translucent = Vec::new();
        let mut bounds = Vec::new();
        for slot in catalog.standalone_slots() {
            let index = slot as usize;
            if slots.len() <= index {
                slots.resize_with(index + 1, || None);
                translucent.resize(index + 1, false);
                bounds.resize(index + 1, [[0.0; 3], [0.0; 3]]);
            }

            let model = catalog.model_by_slot(slot).expect("standalone slot exists");
            let prepared: Vec<_> = model
                .faces
                .iter()
                .filter_map(|face| {
                    let sprite = pack
                        .layer_names
                        .get(&face.layer)
                        .and_then(|name| gui.atlas.sprites.get(name))?;
                    Some(super::minecarts::PreparedModelFace::new(
                        &face.quad, *sprite,
                    ))
                })
                .collect();
            translucent[index] = model.faces.iter().any(|face| face.translucent);
            bounds[index] = face_bounds(&prepared);
            slots[index] = Some(prepared);
        }
        Self {
            generation: pack.render.generation,
            slots,
            translucent,
            bounds,
        }
    }

    pub(super) fn instance_slot(&self, slot: u32) -> Option<InstanceSlot> {
        let index = slot as usize;
        self.slots.get(index)?.is_some().then_some(InstanceSlot {
            translucent: self.translucent[index],
            bounds: self.bounds[index],
        })
    }

    pub(super) fn faces(&self, slot: u32) -> Option<&[super::minecarts::PreparedModelFace]> {
        self.slots.get(slot as usize)?.as_deref()
    }

    pub(super) fn generation(&self) -> u64 {
        self.generation
    }

    /// Vertices and per-slot index ranges for the generation's GPU buffer.
    pub(super) fn prepared_upload(
        &self,
    ) -> (
        Vec<horizon_client::gfx::PreparedModelVertex>,
        Vec<Option<(u32, u32)>>,
    ) {
        let mut vertices = Vec::new();
        let mut ranges = Vec::new();
        for slot in &self.slots {
            let Some(faces) = slot else {
                ranges.push(None);
                continue;
            };
            let index_start = vertices.len() as u32 / 4 * 6;
            for face in faces {
                for corner in 0..4 {
                    vertices.push(face.gpu_vertex(corner));
                }
            }
            let index_count = vertices.len() as u32 / 4 * 6 - index_start;
            ranges.push((index_count > 0).then_some((index_start, index_count)));
        }
        (vertices, ranges)
    }
}

/// `BlockEntityRenderer.getViewDistance`'s default, in blocks.
const VIEW_DISTANCE: f64 = 64.0;

/// Each mod block entity's view distance (`BlockEntityRenderer.getViewDistance`), by block
/// state, as the parts answered `native_block_entity_view_distance` once for each mod block;
/// states with none keep [`VIEW_DISTANCE`]. `furthest` is how far block entities are gathered.
pub(super) struct ViewDistances {
    by_state: FxHashMap<u32, f64>,
    furthest: f64,
}

impl ViewDistances {
    /// The distances of the block states `states` (id, block): `ask` is asked once for each
    /// mod block, never for vanilla's, and an answer that isn't finite and above 0 keeps
    /// [`VIEW_DISTANCE`].
    fn of_states<'a>(
        states: impl Iterator<Item = (u32, &'a str)>,
        mut ask: impl FnMut(&str) -> f64,
    ) -> Self {
        let mut by_block: FxHashMap<&str, f64> = FxHashMap::default();
        let mut by_state = FxHashMap::default();
        for (state, block) in states {
            if block.starts_with("minecraft:") {
                continue;
            }
            let distance = *by_block.entry(block).or_insert_with(|| {
                let distance = ask(block);
                if distance.is_finite() && distance > 0.0 {
                    distance
                } else {
                    VIEW_DISTANCE
                }
            });
            if distance != VIEW_DISTANCE {
                by_state.insert(state, distance);
            }
        }
        let furthest = by_state.values().copied().fold(VIEW_DISTANCE, f64::max);
        Self { by_state, furthest }
    }
    /// How far the block entity of `state` draws.
    fn of(&self, state: u32) -> f64 {
        self.by_state.get(&state).copied().unwrap_or(VIEW_DISTANCE)
    }
}
/// A mod block entity's bounds until its mod says otherwise: the block with
/// the block of margin Horizon culls vanilla's block entities with.
const DEFAULT_BOUNDS: [f32; 6] = [-1.0, -1.0, -1.0, 2.0, 2.0, 2.0];

/// Whether `bounds` (min then max, in blocks from `origin`, the block's corner
/// relative to the camera) meet the frustum; an infinite bound always does
/// (NeoForge's `INFINITE_EXTENT_AABB`), as does a frame without a frustum.
fn in_frustum(frustum: Option<&impl Cull>, origin: Vec3, bounds: [f32; 6]) -> bool {
    if bounds.iter().any(|b| !b.is_finite()) {
        return true;
    }
    let min = origin + Vec3::new(bounds[0], bounds[1], bounds[2]);
    let max = origin + Vec3::new(bounds[3], bounds[4], bounds[5]);
    frustum.is_none_or(|f| f.intersects(min, max))
}

/// One mod block entity's frame, as `submit` gets it: the render state's
/// partial tick, game time and light, and the pose stack the helpers draw
/// under (`native_draw_quad`, `native_draw_cube`, `native_draw_block`).
// Native mods read and drive it; nothing in Horizon does.
pub struct BlockEntityDraw {
    /// The frame's partial tick, 0 to 1 (`BlockEntityRenderState`).
    partial: f32,
    /// The level's game time, for animations.
    game_time: i64,
    /// The client's animation clock, in ticks with the partial tick (`spin`):
    /// the ticks its level ran (`TextureManager.tick`'s count), never set back.
    animation: f64,
    /// The light the helpers draw with: the block's own
    /// (`LevelRenderer.getLightCoords`), 16 times sky light in bits 0..8 and
    /// 16 times block light in bits 8..16; set it to light a part otherwise.
    light: u32,
    /// The block drawn, for `native_draw_item`'s owner.
    block: [i32; 3],
    poses: Vec<Mat4>,
    lights: (Vec3, Vec3),
    vertices: Vec<Vertex>,
    kept: bool,
    /// Where each turning part starts in `vertices` (`spin`), and where the
    /// parts standing still start again (`still`, none).
    spins: Vec<(usize, Option<Spin>)>,
    /// World block entities record a prepared copy instead of CPU vertices.
    /// Shader packs, GUI scenes and mobs leave this clear, so the model stays
    /// in the vertex stream those paths and their spans already cover.
    prepared: bool,
    records: Vec<PreparedRecord>,
    /// What is drawn shows the enchanted armour glint (`native_draw_set_glint`).
    glint: bool,
}

struct PreparedRecord {
    at: usize,
    slot: u32,
    generation: u64,
    pose: Mat4,
    tint: u32,
    light: u32,
}

/// Instance tint in the same bytes the CPU vertex colour uses.
pub(super) fn prepared_tint(rgb: u32) -> [f32; 4] {
    horizon_client::hud_layout::multiply(
        u32::MAX,
        horizon_client::mobs::render::abgr(rgb & 0xFF_FFFF),
    )
    .to_le_bytes()
    .map(|byte| byte as f32 / 255.0)
}

/// An Iris pack (`pack_ids`) or one of Horizon's own packs owns the CPU entity stream.
pub(super) fn prepared_route(
    iris_pack: bool,
    native_pack: bool,
    uploaded: Option<u64>,
    generation: u64,
) -> bool {
    !iris_pack && !native_pack && uploaded == Some(generation)
}

pub(super) fn prepared_instance(
    pose: Mat4,
    origin: DVec3,
    camera: DVec3,
    tint: u32,
    light: u32,
) -> horizon_client::gfx::PreparedModelInstance {
    horizon_client::gfx::PreparedModelInstance::new(
        pose,
        origin,
        camera,
        prepared_tint(tint),
        light,
    )
}

/// A part of a block entity's frame that turns by itself (`BlockEntityDraw::spin`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Spin {
    axis: Vec3,
    pivot: Vec3,
    degrees_per_tick: f32,
    phase: f32,
}

impl Spin {
    /// The turn at animation time `time` (ticks with the partial tick), about
    /// the pivot, in the block's coordinates. Counted in f64: a long session
    /// has more ticks than an f32 holds exactly.
    fn turn(&self, time: f64) -> Mat4 {
        let t = time;
        let degrees =
            (t * f64::from(self.degrees_per_tick) + f64::from(self.phase)).rem_euclid(360.0);
        Mat4::from_translation(self.pivot)
            * Mat4::from_quat(Quat::from_axis_angle(
                self.axis,
                (degrees as f32).to_radians(),
            ))
            * Mat4::from_translation(-self.pivot)
    }
}

/// `vertices`, drawn relative to the block, moved to the camera by `origin`
/// and each part of `spins` (starts relative to `vertices`) turned as it is
/// at animation time `time`, onto `out`.
pub(super) fn place_turning(
    vertices: &[Vertex],
    spins: &[(usize, Option<Spin>)],
    time: f64,
    origin: Vec3,
    out: &mut Vec<Vertex>,
) {
    let mut turn: Option<Mat4> = None;
    let mut next = spins.iter().peekable();
    for (i, v) in vertices.iter().enumerate() {
        while let Some((start, spin)) = next.next_if(|(start, _)| *start <= i) {
            let _ = start;
            turn = spin.map(|s| s.turn(time));
        }
        let mut v = *v;
        if let Some(m) = turn {
            v.pos = m.transform_point3(Vec3::from_array(v.pos)).to_array();
            if v.normal[3] != 0 {
                let n = Vec3::new(
                    f32::from(v.normal[0]),
                    f32::from(v.normal[1]),
                    f32::from(v.normal[2]),
                );
                let n = m.transform_vector3(n);
                v.normal = [
                    n.x.round().clamp(-127.0, 127.0) as i8,
                    n.y.round().clamp(-127.0, 127.0) as i8,
                    n.z.round().clamp(-127.0, 127.0) as i8,
                    v.normal[3],
                ];
            }
        }
        v.pos = (Vec3::from_array(v.pos) + origin).to_array();
        out.push(v);
    }
}

#[allow(dead_code)]
impl BlockEntityDraw {
    /// A frame drawn from `pose` (relative to the camera), lit by `light` and
    /// `lights`, adding to `vertices`; `block` is where `native_draw_item`'s
    /// owner stands. A mob's frame (`native_render_living_pre`) is made this way.
    pub(super) fn posed(
        partial: f32,
        game_time: i64,
        light: u32,
        block: [i32; 3],
        pose: Mat4,
        lights: (Vec3, Vec3),
        vertices: Vec<Vertex>,
    ) -> Self {
        Self {
            partial,
            game_time,
            animation: 0.0,
            light,
            block,
            poses: vec![pose],
            lights,
            vertices,
            kept: false,
            spins: Vec::new(),
            prepared: false,
            records: Vec::new(),
            glint: false,
        }
    }

    /// This frame on the client's animation clock (`Game::animation_time`),
    /// which turns its `spin` parts and `animation_time` reads.
    pub(super) fn animated(mut self, time: f64) -> Self {
        self.animation = time;
        self
    }
    /// The frame's time on the animation clock (`native_draw_animation_time`).
    pub(super) fn animation(&self) -> f64 {
        self.animation
    }

    fn spinning(&self) -> bool {
        self.spins.last().is_some_and(|(_, spin)| spin.is_some())
    }

    /// Record a prepared copy at the current vertex, unless this draw is CPU-only, spinning or
    /// glinting (the glint is the CPU vertices' own).
    fn defer_model(&mut self, slot: u32, generation: u64, tint: u32) -> bool {
        if !self.prepared || self.spinning() || self.glint {
            return false;
        }
        self.records.push(PreparedRecord {
            at: self.vertices.len(),
            slot,
            generation,
            pose: self.pose(),
            tint,
            light: self.light,
        });
        true
    }

    fn bake_recorded(&mut self, slots: &[Option<Vec<super::minecarts::PreparedModelFace>>]) {
        while let Some(record) = self.records.pop() {
            let Some(faces) = slots.get(record.slot as usize).and_then(Option::as_deref) else {
                continue;
            };
            let mut extra = Vec::new();
            super::minecarts::emit_model_faces(
                faces.iter().copied().map(|face| (face, record.light)),
                record.pose,
                true,
                |index| (index >= 0).then_some(record.tint & 0xFF_FFFF),
                &mut extra,
            );
            super::minecarts::scale_tint_alpha(&mut extra, faces, record.tint);
            let count = extra.len();
            for (at, _) in &mut self.spins {
                if *at >= record.at {
                    *at += count;
                }
            }
            self.vertices.splice(record.at..record.at, extra);
        }
    }

    fn push_instances(
        &mut self,
        origin: DVec3,
        camera: DVec3,
        out: &mut Vec<horizon_client::gfx::PreparedModelDraw>,
    ) {
        out.extend(
            self.records
                .drain(..)
                .map(|record| horizon_client::gfx::PreparedModelDraw {
                    cpu_vertices: record.at as u32,
                    generation: record.generation,
                    slot: record.slot,
                    instance: {
                        let mut instance = prepared_instance(
                            record.pose,
                            origin,
                            camera,
                            record.tint,
                            record.light,
                        );
                        instance.tint[3] = (record.tint >> 24) as f32 / 255.0;
                        instance
                    },
                }),
        );
    }
    /// The vertices drawn, with those it was made with first.
    pub(super) fn into_vertices(mut self) -> Vec<Vertex> {
        super::draw_boundary::truncate(&mut self.vertices, super::draw_boundary::MAX_DRAW_VERTICES);
        self.vertices
    }
    /// The vertices drawn and where its turning parts start in them (`spin`).
    pub(super) fn into_turning(mut self) -> (Vec<Vertex>, Vec<(usize, Option<Spin>)>) {
        super::draw_boundary::truncate(&mut self.vertices, super::draw_boundary::MAX_DRAW_VERTICES);
        self.spins.retain(|(at, _)| *at <= self.vertices.len());
        (self.vertices, self.spins)
    }
    /// `PoseStack.pushPose`: `pop` comes back to the pose as it is now.
    fn push(&mut self) {
        let pose = self.pose();
        self.poses.push(pose);
    }
    /// `PoseStack.popPose`; the block's own pose is never popped.
    fn pop(&mut self) {
        if self.poses.len() > 1 {
            self.poses.pop();
        }
    }
    /// Moves what is drawn next by `by`, in blocks.
    fn translate(&mut self, by: [f32; 3]) {
        self.apply(Mat4::from_translation(Vec3::from_array(by)));
    }
    /// Turns what is drawn next by `degrees` about `axis` (counterclockwise
    /// seen from the axis' positive end, as `Axis.rotationDegrees`) through
    /// `pivot`, in blocks from the pose's origin: `[0.5; 3]` is the block's centre.
    fn rotate_about(&mut self, axis: [f32; 3], degrees: f32, pivot: [f32; 3]) {
        let axis = Vec3::from_array(axis).normalize_or(Vec3::Y);
        let pivot = Vec3::from_array(pivot);
        self.apply(
            Mat4::from_translation(pivot)
                * Mat4::from_quat(Quat::from_axis_angle(axis, degrees.to_radians()))
                * Mat4::from_translation(-pivot),
        );
    }
    /// Scales what is drawn next by `by` about the pose's origin.
    fn scale(&mut self, by: [f32; 3]) {
        self.apply(Mat4::from_scale(Vec3::from_array(by)));
    }
    /// Keeps what this call drew: the block is drawn the same again, with
    /// neither `native_block_entity_submit` nor
    /// `native_block_entity_render_bounding_box` called, until its state,
    /// its block entity (what the server sent), its light or the resource
    /// packs change. Call it only when what you drew reads none of
    /// `partial`, `game_time`, the blocks around it or anything else of
    /// yours, and moves nothing by itself but through `spin`: an idle machine,
    /// or a shaft turning at a steady speed, not one whose speed changes from
    /// frame to frame. Kept geometry stands still: an enchanted item's glint, and an
    /// item drawn with `native_draw_item` whose model reads the time (a clock,
    /// a compass), stop where they were.
    fn keep(&mut self) {
        self.kept = true;
    }
    /// What is drawn next turns by itself: `degrees_per_tick` degrees each
    /// tick of this client's animation clock (`animation`; a shaft at `rpm`
    /// turns `rpm * 0.3`, as Create's do), about `axis` through `pivot`, both
    /// in blocks from the block's corner whatever the pose, counterclockwise
    /// seen from the axis' positive end. The angle is `animation *
    /// degrees_per_tick + phase`. The clock is the client's own
    /// (`Game::animation_time`), not the game time, which a server's time
    /// updates set back: so a part turns smoothly. Draw the part at rest; the
    /// game turns it each frame. With `keep` it goes on turning with no call
    /// of `native_block_entity_submit` until what it was drawn with changes.
    /// With a new speed, pass `old_angle - animation * new_speed` as the
    /// phase, or it jumps. Quads drawn while it is active are lit where they
    /// turn to (`quad`). Until `still` or the next `spin`. A block entity's
    /// frame only: a mob's (`native_render_living_pre`) draws it at rest. API
    /// @API:spinning_geometry@.
    pub fn spin(&mut self, axis: [f32; 3], pivot: [f32; 3], degrees_per_tick: f32, phase: f32) {
        let spin = Spin {
            axis: Vec3::from_array(axis).normalize_or(Vec3::Y),
            pivot: Vec3::from_array(pivot),
            degrees_per_tick: if degrees_per_tick.is_finite() {
                degrees_per_tick
            } else {
                0.0
            },
            phase: if phase.is_finite() { phase } else { 0.0 },
        };
        self.spins.push((self.vertices.len(), Some(spin)));
    }
    /// What is drawn next stands still again, after `spin`.
    /// API @API:spinning_geometry@.
    pub fn still(&mut self) {
        self.spins.push((self.vertices.len(), None));
    }
    fn apply(&mut self, m: Mat4) {
        if let Some(pose) = self.poses.last_mut() {
            *pose *= m;
        }
    }
    pub(super) fn pose(&self) -> Mat4 {
        self.poses.last().copied().unwrap_or(Mat4::IDENTITY)
    }
    pub(super) fn vertices_mut(&mut self) -> &mut Vec<Vertex> {
        &mut self.vertices
    }
    /// The light the helpers draw with (`native_draw_light`).
    pub(super) fn light(&self) -> u32 {
        self.light
    }
    /// The vertices from `start` on show the enchanted armour glint when it is on
    /// (`native_draw_set_glint`): `ARMOR_GLINT` at their own texture coordinates, as
    /// `armorCutoutNoCullGlint` draws over a model on its atlas.
    fn glint_from(&mut self, start: usize) {
        if !self.glint {
            return;
        }
        for v in self.vertices.iter_mut().skip(start) {
            v.layer = (v.layer & !0xFFFF) | horizon_client::mobs::render::ARMOR_GLINT;
            v.glint_uv = v.uv;
        }
    }
    /// A quad of `corners` (blocks, under the pose) with unit UVs, shaded as
    /// vanilla's block entity models are (`Lighting`'s two lights).
    fn quad(&mut self, corners: [[f32; 3]; 4], uv: [[f32; 2]; 4], sprite: Rect, tint: u32) {
        let pose = self.pose();
        let at = corners.map(|c| pose.transform_point3(Vec3::from_array(c)));
        if !super::draw_boundary::quad_allowed(
            at.map(|p| p.to_array()),
            uv,
            self.vertices.len(),
            super::draw_boundary::MAX_DRAW_VERTICES,
        ) {
            return;
        }
        let normal = (at[1] - at[0]).cross(at[2] - at[0]).normalize_or_zero();
        let normal = if normal == Vec3::ZERO {
            (at[2] - at[1]).cross(at[3] - at[1]).normalize_or(Vec3::Y)
        } else {
            normal
        };
        // A turning part is lit where it turns to (`place_turning` turns the
        // normal, the shader lights it, as `draw_block`'s faces are lit);
        // a part standing still keeps its light in its colour.
        let (color, normal) = if self.spinning() {
            let n = (normal * 127.0).round();
            (shaded(tint, 1.0), [n.x as i8, n.y as i8, n.z as i8, 127])
        } else {
            (shaded(tint, diffuse(normal, self.lights)), [0; 4])
        };
        for (p, uv) in at.into_iter().zip(uv) {
            self.vertices.push(Vertex {
                pos: p.to_array(),
                uv: [
                    sprite.u0 + (sprite.u1 - sprite.u0) * uv[0],
                    sprite.v0 + (sprite.v1 - sprite.v0) * uv[1],
                ],
                layer: 0,
                color,
                light: self.light,
                normal,
                glint_uv: [0.0, 0.0],
            });
        }
    }
}

/// 0xRRGGBB `tint` times `brightness`, as an opaque vertex colour.
fn shaded(tint: u32, brightness: f32) -> u32 {
    let c = |shift: u32| (((tint >> shift) & 255) as f32 * brightness) as u32;
    0xFF00_0000 | c(0) << 16 | c(8) << 8 | c(16)
}

/// Game ticks kept geometry stays after it was last drawn, as signs' text.
const KEPT_FOR: i64 = 100;

/// What kept geometry was drawn with besides its block entity: drawn again
/// when any of it changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct KeptKey {
    dim: Dim,
    state: u32,
    light: u32,
    /// `Font::epoch` when it was drawn: a cache reset moves glyphs in the
    /// atlas, so text a mod kept (`native_draw_text`) is drawn again, as a
    /// sign's kept text is.
    glyphs: u64,
}

struct KeptEntry {
    key: KeptKey,
    /// Of the block entity it was drawn from: equal, nothing changed it.
    revision: ModRevision,
    bounds: [f32; 6],
    /// Game time it was last drawn.
    used: i64,
    /// Relative to the block's corner.
    vertices: Vec<Vertex>,
    /// Its turning parts (`BlockEntityDraw::spin`), from the start of `vertices`.
    spins: Vec<(usize, Option<Spin>)>,
}

/// Geometry mods kept (`BlockEntityDraw::keep`), by position. As
/// `SignTexts` keeps a sign's text, it is kept relative to the block and
/// moved to the camera each frame.
#[derive(Default)]
pub(super) struct KeptGeometry {
    entries: FxHashMap<[i32; 3], KeptEntry>,
    /// Game time of the last sweep of what is out of view.
    swept: i64,
}

impl KeptGeometry {
    /// Drops what was not drawn for `KEPT_FOR` ticks, once every `KEPT_FOR`.
    fn sweep(&mut self, now: i64) {
        if (now - self.swept).abs() >= KEPT_FOR {
            self.swept = now;
            self.entries
                .retain(|_, e| (now - KEPT_FOR..=now).contains(&e.used));
        }
    }
    /// What is kept at `pos` when it was drawn with `key` and its block
    /// entity at `revision`, marked drawn at `now`.
    fn get(
        &mut self,
        pos: [i32; 3],
        key: KeptKey,
        revision: ModRevision,
        now: i64,
    ) -> Option<&KeptEntry> {
        let entry = self
            .entries
            .get_mut(&pos)
            .filter(|e| e.key == key && e.revision == revision)?;
        entry.used = now;
        Some(entry)
    }
    fn keep(
        &mut self,
        pos: [i32; 3],
        key: KeptKey,
        revision: ModRevision,
        bounds: [f32; 6],
        vertices: &[Vertex],
        spins: Vec<(usize, Option<Spin>)>,
        now: i64,
    ) {
        let mut kept = self
            .entries
            .remove(&pos)
            .map_or_else(Vec::new, |e| e.vertices);
        kept.clear();
        kept.extend_from_slice(vertices);
        self.entries.insert(
            pos,
            KeptEntry {
                key,
                revision,
                bounds,
                used: now,
                vertices: kept,
                spins,
            },
        );
    }
    fn forget(&mut self, pos: [i32; 3]) {
        self.entries.remove(&pos);
    }
    /// Forgets everything: the atlas's sprites moved.
    pub(super) fn clear(&mut self) {
        self.entries.clear();
    }
}

impl Game<'_> {
    /// The mod block entities within view distance of `camera` whose block's
    /// template has none, which the mesher's block entity lists (made from
    /// the template) leave out: where they are and their block's state, for
    /// `mod_block_entity_geometry`. From the per-chunk list of
    /// `BlockEntities::mods_near`, not a scan of every block entity.
    /// The client's animation clock, in ticks: the ticks its level has run
    /// (`texture_ticks`, `TextureManager.tick`'s count) and the level's partial
    /// tick (`Clock::fraction`, held while frozen), never the camera's, which
    /// runs on in a frozen level and would turn parts back as it wraps.
    /// Pausing and `/tick freeze` hold it and `SetTime` never sets it back, so a
    /// `spin` part turns smoothly whatever the server's clock does; each client
    /// counts from its own start.
    pub(super) fn animation_time(&self) -> f64 {
        self.texture_ticks as f64 + self.clock.fraction()
    }
    pub(super) fn untemplated_mod_block_entities(&self, camera: DVec3) -> Vec<([i32; 3], u32)> {
        self.world
            .block_entities
            .mods_near(camera.x, camera.z, self.view_distances().furthest)
            .map(|p| ([p.0, p.1, p.2], self.world.block(p.0, p.1, p.2).0))
            .filter(|&(_, state)| !self.res.facts().get(BlockStateId(state)).block_entity)
            .collect()
    }
    /// The mod block entities' view distances: the parts are asked once for each mod block
    /// (`native_block_entity_view_distance`) the first time they're needed, and kept.
    fn view_distances(&self) -> &ViewDistances {
        self.mod_view_distances.get_or_init(|| {
            let registry = self.pack.assets.registry;
            let states = (0..registry.len() as u32).filter_map(|i| {
                registry
                    .state(BlockStateId(i))
                    .map(|state| (i, state.name.as_str()))
            });
            ViewDistances::of_states(states, |block| {
                let mut distance = VIEW_DISTANCE;
                self.native_block_entity_view_distance(block, &mut distance);
                distance
            })
        })
    }
    /// `native_block_entity_submit` for each of `blocks` (in drawn sections,
    /// drawn by no vanilla renderer) whose block entity is a mod's, closer than
    /// `BlockEntityRenderer.getViewDistance` to the camera (`shouldRender`)
    /// and with its bounds (`native_block_entity_render_bounding_box`) in the
    /// frustum. Entity occlusion culling is for ordinary entities; block
    /// entities use these renderer-provided bounds instead.
    pub(super) fn mod_block_entity_geometry<'a>(
        &self,
        blocks: impl Iterator<Item = &'a ([i32; 3], u32)>,
        camera: DVec3,
        partial: f32,
        out: &mut Vec<Vertex>,
    ) {
        let mut draw = BlockEntityDraw {
            partial,
            game_time: self.world.game_time,
            animation: self.animation_time(),
            light: 0,
            block: [0; 3],
            poses: Vec::new(),
            lights: diffuse_lights(self.nether_lighting()),
            vertices: std::mem::take(out),
            kept: false,
            spins: Vec::new(),
            prepared: prepared_route(
                self.pack_ids.is_some(),
                !self.native_shaders.picked.is_empty(),
                self.renderer
                    .as_ref()
                    .and_then(|renderer| renderer.prepared_generation()),
                self.standalone_geometry.generation(),
            ),
            records: Vec::new(),
            glint: false,
        };
        let now = self.world.game_time;
        let mut kept = self.kept_block_entities.borrow_mut();
        kept.sweep(now);
        let distances = self.view_distances();
        for &(pos, state) in blocks {
            let corner = DVec3::new(f64::from(pos[0]), f64::from(pos[1]), f64::from(pos[2]));
            // Vec3.closerThan: strictly closer.
            let distance = distances.of(state);
            if (corner + 0.5).distance_squared(camera) >= distance * distance {
                continue;
            }
            let Some(BlockEntity::Mod(entity)) =
                self.world.block_entities.get(&(pos[0], pos[1], pos[2]))
            else {
                continue;
            };
            let origin = (corner - camera).as_vec3();
            let light = vertex_light(self.world.light(pos[0], pos[1], pos[2]));
            let key = KeptKey {
                dim: self.dim,
                state,
                light,
                glyphs: self.gui.atlas.font.epoch(),
            };
            if let Some(entry) = kept.get(pos, key, entity.revision(), now) {
                if in_frustum(self.view_frustum.as_ref(), origin, entry.bounds) {
                    let start = draw.vertices.len();
                    self.mark_block_entity(start, state);
                    if entry.spins.is_empty() {
                        draw.vertices.extend(entry.vertices.iter().map(|v| Vertex {
                            pos: (Vec3::from_array(v.pos) + origin).to_array(),
                            ..*v
                        }));
                    } else {
                        place_turning(
                            &entry.vertices,
                            &entry.spins,
                            draw.animation,
                            origin,
                            &mut draw.vertices,
                        );
                    }
                }
                continue;
            }
            let id = BlockStateId(state);
            let block = &*self.res.facts().get(id).name;
            let mut bounds = DEFAULT_BOUNDS;
            self.api_block_entity_render_bounding_box(pos, block, id, entity, &mut bounds);
            if !in_frustum(self.view_frustum.as_ref(), origin, bounds) {
                continue;
            }
            let start = draw.vertices.len();
            self.mark_block_entity(start, state);
            // Drawn relative to the block, then moved to the camera, so what
            // is kept can be moved again.
            draw.block = pos;
            draw.poses.clear();
            draw.poses.push(Mat4::IDENTITY);
            draw.light = light;
            draw.kept = false;
            draw.spins.clear();
            draw.records.clear();
            draw.glint = false;
            self.api_block_entity_submit(pos, block, id, entity, &mut draw);
            self.finish_prepared_draw(&mut draw, corner, camera);
            // The turning parts, from the start of this block's vertices.
            let spins: Vec<(usize, Option<Spin>)> = draw
                .spins
                .drain(..)
                .map(|(at, spin)| (at.saturating_sub(start), spin))
                .collect();
            if draw.kept {
                kept.keep(
                    pos,
                    key,
                    entity.revision(),
                    bounds,
                    &draw.vertices[start..],
                    spins.clone(),
                    now,
                );
            } else {
                kept.forget(pos);
            }
            if spins.is_empty() {
                for v in &mut draw.vertices[start..] {
                    v.pos = (Vec3::from_array(v.pos) + origin).to_array();
                }
            } else {
                let drawn = draw.vertices.split_off(start);
                place_turning(&drawn, &spins, draw.animation, origin, &mut draw.vertices);
            }
        }
        *out = draw.vertices;
    }

    pub(super) fn prepared_copy_room(&self, already: u64, incoming: usize) -> Option<usize> {
        let room = self
            .renderer
            .as_ref()
            .map(|renderer| renderer.prepared_instance_room(already, incoming));
        #[cfg(test)]
        let room = room.or_else(|| horizon_client::gfx::capped_prepared_room(already, incoming));
        room
    }

    /// Keep, spin, or no renderer bakes every copy into the vertex span.
    /// Otherwise copies that fit the instance buffer are staged, and the rest are
    /// baked at their own cut so they stay after the instanced prefix.
    fn finish_prepared_draw(&self, draw: &mut BlockEntityDraw, origin: DVec3, camera: DVec3) {
        if draw.records.is_empty() {
            return;
        }
        if draw.kept || !draw.spins.is_empty() {
            draw.bake_recorded(&self.standalone_geometry.slots);
            return;
        }
        let already = self.prepared_model_draws.borrow().len() as u64;
        let incoming = draw.records.len();
        let Some(room) = self.prepared_copy_room(already, incoming) else {
            draw.bake_recorded(&self.standalone_geometry.slots);
            return;
        };
        if room == 0 {
            draw.bake_recorded(&self.standalone_geometry.slots);
            return;
        }
        let overflow = (room < draw.records.len()).then(|| draw.records.split_off(room));
        draw.push_instances(origin, camera, &mut self.prepared_model_draws.borrow_mut());
        if let Some(overflow) = overflow {
            draw.records = overflow;
            draw.bake_recorded(&self.standalone_geometry.slots);
        }
    }
}

/// Helpers for drawing mod block entities, kept as stable as the hook points: the
/// methods of `BlockEntityDrawContext`.
// Native mods use these; nothing in Horizon does.
#[allow(dead_code)]
impl Game<'_> {
    /// `PoseStack.pushPose`: `pop` comes back to the pose as it is now.
    pub(super) fn native_draw_push(&self, draw: &mut BlockEntityDraw) {
        draw.push();
    }
    /// `PoseStack.popPose`; the block's own pose is never popped.
    pub(super) fn native_draw_pop(&self, draw: &mut BlockEntityDraw) {
        draw.pop();
    }
    /// Moves what is drawn next by `by`, in blocks.
    pub(super) fn native_draw_translate(&self, draw: &mut BlockEntityDraw, by: [f32; 3]) {
        draw.translate(by);
    }
    /// Turns what is drawn next by `degrees` about `axis` (counterclockwise
    /// seen from the axis' positive end, as `Axis.rotationDegrees`) through
    /// `pivot`, in blocks from the pose's origin: `[0.5; 3]` is the block's centre.
    pub(super) fn native_draw_rotate_about(
        &self,
        draw: &mut BlockEntityDraw,
        axis: [f32; 3],
        degrees: f32,
        pivot: [f32; 3],
    ) {
        draw.rotate_about(axis, degrees, pivot);
    }
    /// Scales what is drawn next by `by` about the pose's origin.
    pub(super) fn native_draw_scale(&self, draw: &mut BlockEntityDraw, by: [f32; 3]) {
        draw.scale(by);
    }
    /// What is drawn next turns by itself on the animation clock (`BlockEntityDraw::spin`).
    pub(super) fn native_draw_spin(
        &self,
        draw: &mut BlockEntityDraw,
        axis: [f32; 3],
        pivot: [f32; 3],
        degrees_per_tick: f32,
        phase: f32,
    ) {
        draw.spin(axis, pivot, degrees_per_tick, phase);
    }
    /// What is drawn next stands still again, after `spin`.
    pub(super) fn native_draw_still(&self, draw: &mut BlockEntityDraw) {
        draw.still();
    }
    /// Keeps what this call drew, with neither `native_block_entity_submit` nor
    /// `native_block_entity_render_bounding_box` called until its state, block entity,
    /// light or resource packs change. Parts marked with `spin` keep turning on the
    /// animation clock; other geometry stays as submitted. Do not bake frame-dependent
    /// values into kept vertices: item glint and time-dependent item models stop
    /// where they were, and neighboring blocks do not invalidate the cache.
    pub(super) fn native_draw_keep(&self, draw: &mut BlockEntityDraw) {
        draw.keep();
    }
    /// The frame's partial tick, 0 to 1 (`BlockEntityRenderState`).
    pub(super) fn native_draw_partial(&self, draw: &BlockEntityDraw) -> f32 {
        draw.partial
    }
    /// The level's game time, for animations.
    pub(super) fn native_draw_game_time(&self, draw: &BlockEntityDraw) -> i64 {
        draw.game_time
    }
    /// The frame on this client's animation clock, in ticks with the partial tick
    /// (`Game::animation_time`): what turns `spin` parts.
    pub(super) fn native_draw_animation_time(&self, draw: &BlockEntityDraw) -> f64 {
        draw.animation
    }
    /// The light the helpers draw with: the block's own
    /// (`LevelRenderer.getLightCoords`), 16 times sky light in bits 0..8 and
    /// 16 times block light in bits 8..16.
    pub(super) fn native_draw_light(&self, draw: &BlockEntityDraw) -> u32 {
        draw.light
    }
    /// Lights what is drawn next with `light` (as `native_draw_light` reads it).
    pub(super) fn native_draw_set_light(&self, draw: &mut BlockEntityDraw, light: u32) {
        draw.light = light;
    }
    /// What is drawn next shows the enchanted armour glint, as an enchanted piece of armour does
    /// (`RenderTypes.armorCutoutNoCullGlint`: `enchanted_glint_armor` scrolling over the quads'
    /// own texture coordinates), until `native_draw_set_glint(false)`: quads, boxes, blocks,
    /// models and model parts, not items (an item's own foil), text, terrain models or fluids.
    pub(super) fn native_draw_set_glint(&self, draw: &mut BlockEntityDraw, glint: bool) {
        draw.glint = glint;
    }
    /// Draws a quad with `corners` in blocks under `draw`'s pose, in a model
    /// face's order (top left, bottom left, bottom right, top right as seen
    /// from its front), textured with the `uv` rectangle (u0, v0, u1, v1 in
    /// texels of 16 per side) of `sprite` (`mymod:entity/screen`,
    /// `mymod:block/casing`, `block/stone`) times the 0xRRGGBB `tint`
    /// (0xFFFFFF for none). False for an unknown sprite.
    pub(super) fn native_draw_quad(
        &self,
        draw: &mut BlockEntityDraw,
        sprite: &str,
        corners: [[f32; 3]; 4],
        uv: [f32; 4],
        tint: u32,
    ) -> bool {
        let Some(rect) = self.gui.atlas.sprites.get(sprite).copied() else {
            return false;
        };
        let [u0, v0, u1, v1] = uv.map(|t| t / 16.0);
        let start = draw.vertices.len();
        draw.quad(
            corners,
            [[u0, v0], [u0, v1], [u1, v1], [u1, v0]],
            rect,
            tint,
        );
        draw.glint_from(start);
        true
    }

    /// Draws `text` under `draw`'s pose as vanilla's `Font.drawInBatch` draws a
    /// component in the world (a sign's line, a text display's): in the pose's
    /// x-y plane, one unit a font pixel, y down, its left end at `at`, facing
    /// +z. Scale the pose first as a sign does (`draw.scale([1.0 / 64.0,
    /// -1.0 / 64.0, 1.0 / 64.0])` for its letters, 8 pixels high). It is drawn
    /// with its styles, through the path name tags and text displays use
    /// (`HudBatch::text_styled_world`): each span's colour (the rest in the
    /// 0xRRGGBB `color`), bold, italic, underline, strikethrough, obfuscated,
    /// its font, inline objects and `§` codes, right-to-left text in visual
    /// order. `glowing` text is full bright (a glow ink sac's), the rest lit by
    /// `draw.light`. With `outline`, a 0xRRGGBB colour (`Some(0)` is black),
    /// each glyph is ringed with it as glowing sign text is
    /// (`Font.drawInBatch8xOutline`). Returns the width drawn, in font pixels
    /// (`Font.width`): centre a line by starting it at minus half its width.
    /// Obfuscated glyphs change only when the block is drawn again, so kept
    /// text (`keep`) stands still. API @API:draw_text@.
    pub(super) fn native_draw_text(
        &self,
        draw: &mut BlockEntityDraw,
        text: &Text,
        at: [f32; 2],
        color: u32,
        glowing: bool,
        outline: Option<u32>,
    ) -> f32 {
        let opaque =
            |c: u32| horizon_client::hud::rgba((c >> 16) as u8, (c >> 8) as u8, c as u8, 255);
        let atlas = &self.gui.atlas;
        let mut batch = horizon_client::hud::HudBatch::scratch([1, 1]);
        let (width, front) = match outline {
            Some(ring) => batch.text_styled_outline_world(
                atlas,
                text,
                at[0],
                at[1],
                opaque(color),
                opaque(ring),
            ),
            None => (
                batch.text_styled_world(atlas, text, at[0], at[1], opaque(color), false),
                0,
            ),
        };
        // Glyphs new to the atlas upload with this frame (`Game::text_patches`).
        self.text_patches.borrow_mut().append(&mut batch.patches);
        let light = if glowing { 240 | 240 << 8 } else { draw.light };
        let pose = draw.pose();
        for (i, quad) in batch.vertices.as_chunks::<6>().0.iter().enumerate() {
            // The text sits a hair in front of its outline, as a sign's does
            // (`TEXT_OVER_OUTLINE`): one mesh, so no polygon offset.
            let lift = if outline.is_some() && i * 6 >= front {
                TEXT_OVER_OUTLINE
            } else {
                0.0
            };
            let corners = horizon_client::text_display::CORNERS.map(|c| quad[c]);
            let at = corners.map(|v| {
                pose.transform_point3(Vec3::new(v.pos[0], v.pos[1], v.depth + lift))
                    .to_array()
            });
            if !super::draw_boundary::quad_allowed(
                at,
                corners.map(|v| v.uv),
                draw.vertices.len(),
                super::draw_boundary::MAX_DRAW_VERTICES,
            ) {
                continue;
            }
            for (pos, v) in at.into_iter().zip(corners) {
                let layer = if v.text == 0 {
                    0
                } else if outline.is_some() && i * 6 >= front {
                    horizon_client::gfx::WORLD_TEXT_POLYGON_OFFSET_OVERLAY
                } else {
                    horizon_client::gfx::WORLD_TEXT_OVERLAY
                };
                draw.vertices.push(v.world_text_vertex(pos, layer, light));
            }
        }
        width.ceil()
    }
    /// The width of `text` in font pixels, as `draw_text` draws it, styles
    /// included (`Font.width`), to lay a line out before drawing it.
    pub(super) fn native_draw_text_width(&self, _draw: &BlockEntityDraw, text: &Text) -> f32 {
        self.gui.atlas.font.width_text(text)
    }

    /// Draws a box from `from` to `to` (texels of 16 per block, as a block
    /// model's element) under `draw`'s pose, with the faces given, by
    /// `Direction` (down, up, north, south, west, east), baked as a model
    /// element's are (`FaceBakery`), times the 0xRRGGBB `tint`. A turned box
    /// is drawn under a turned pose (`BlockEntityDraw::rotate_about`). False
    /// when a face's sprite is unknown; that face is left out.
    pub(super) fn native_draw_cube(
        &self,
        draw: &mut BlockEntityDraw,
        from: [f32; 3],
        to: [f32; 3],
        faces: [Option<CubeFace<'_>>; 6],
        tint: u32,
    ) -> bool {
        let mut all = true;
        let start = draw.vertices.len();
        for (direction, face) in Direction::ALL.into_iter().zip(faces) {
            let Some(face) = face else { continue };
            let Some(rect) = self.gui.atlas.sprites.get(face.sprite).copied() else {
                all = false;
                continue;
            };
            let uv = face.uv.unwrap_or_else(|| default_uv(from, to, direction));
            let material = Material {
                sprite: String::new(),
                force_translucent: false,
            };
            if let Ok(quad) = bake_flat_face(from, to, uv, direction, material, -1) {
                draw.quad(quad.positions, quad.uv, rect, tint);
            }
        }
        draw.glint_from(start);
        all
    }

    /// Draws block `block`'s model (`mymod:cog`, any block with a model) in
    /// the state with `properties` (`[("axis", "x")]`, the rest default)
    /// under `draw`'s pose, as vanilla's `submitBlockModel` draws a block in
    /// an entity's place: a block's baked model, with its default tints. A
    /// moving part that is no block is a standalone model
    /// (`native_draw_model`). False for an unknown block or property.
    pub(super) fn native_draw_block(
        &self,
        draw: &mut BlockEntityDraw,
        block: &str,
        properties: &[(&str, &str)],
    ) -> bool {
        let registry = &self.pack.assets.registry;
        let Some(mut state) = registry
            .default_state(block)
            .and_then(|id| registry.state(id))
            .cloned()
        else {
            return false;
        };
        for (key, value) in properties {
            match state.properties.get_mut(*key) {
                Some(v) => *v = (*value).to_owned(),
                None => return false,
            }
        }
        let Some(id) = registry.id(&state) else {
            return false;
        };
        let pose = draw.pose();
        let start = draw.vertices.len();
        self.block_model_vertices(id, 42, pose, draw.light, true, &mut draw.vertices);
        draw.glint_from(start);
        true
    }

    /// Resolve a registered standalone model once in `client_setup` and again in
    /// `client_resources_reloaded`, not each frame. Resource-pack overrides and other
    /// namespaces use the normal shared model store; no resource is read or baked here.
    pub(super) fn native_model(&self, id: &Identifier) -> Result<ModelRef, ModelError> {
        self.pack.render.model(id)
    }

    /// Draws the resolved standalone model under `draw`'s pose: unturned, from
    /// the block's lower north-west corner, lit by `draw.light`. Faces with a tint
    /// index are multiplied by `tint` (`0xAARRGGBB`, the same as `WorldQuad::color`;
    /// `0xFFFFFFFF` for none), alpha included. Faces with no tint index stay opaque.
    /// A stale generation or absent slot returns an error without appending geometry.
    pub(super) fn native_draw_model(
        &self,
        draw: &mut BlockEntityDraw,
        model: ModelRef,
        tint: u32,
    ) -> Result<(), ModelError> {
        use mod_api::__private::game::Fields;
        let fields = model.fields();
        if fields.generation != self.standalone_geometry.generation() {
            return Err(ModelError::StaleModel);
        }
        let faces = self
            .standalone_geometry
            .slots
            .get(fields.slot as usize)
            .and_then(Option::as_ref)
            .ok_or(ModelError::UnknownModel)?;
        if draw.defer_model(fields.slot, fields.generation, tint) {
            return Ok(());
        }
        let light = draw.light;
        let start = draw.vertices.len();
        super::minecarts::emit_model_faces(
            faces.iter().copied().map(|face| (face, light)),
            draw.pose(),
            true,
            |index| (index >= 0).then_some(tint & 0xFF_FFFF),
            &mut draw.vertices,
        );
        super::minecarts::scale_tint_alpha(&mut draw.vertices[start..], faces, tint);
        draw.glint_from(start);
        Ok(())
    }

    /// Draws model part `part` and the parts under it under `draw`'s pose, as
    /// vanilla's `ModelPart.render` does: each part moved to its place (in
    /// texels, 16 to a block), turned about z, then y, then x, and scaled,
    /// its faces textured from `sprite` (`mymod:entity/golem`, a content
    /// mod's `assets/mymod/textures/entity/golem.png`, or vanilla's
    /// `entity/zombie/zombie`) times the 0xRRGGBB `tint`. A part that isn't
    /// `visible` draws nothing, one that skips drawing (`skip_draw`) only its
    /// children. A mob's model is built in the model's own frame (+y down,
    /// its front towards -z, its feet 24 texels down): in `native_render_living_pre`,
    /// `draw.scale([1.0, -1.0, -1.0])` then `draw.translate([0.0, -1.501,
    /// 0.0])` first, as `LivingEntityRenderer` does. False for an unknown
    /// sprite. API @API:model_layers@.
    pub(super) fn native_draw_model_part(
        &self,
        draw: &mut BlockEntityDraw,
        part: &ModelPart,
        sprite: &str,
        tint: u32,
    ) -> bool {
        let Some(rect) = self.gui.atlas.sprites.get(sprite).copied() else {
            return false;
        };
        let start = draw.vertices.len();
        draw_model_part(draw, part, rect, tint);
        draw.glint_from(start);
        true
    }

    /// Entity model layer `layer` baked into its `ModelPart` tree, each part
    /// at its pose, as `EntityModelSet.bakeLayer` bakes it: one a native mod
    /// registered (`native_register_layer_definitions`), or vanilla's, by the name
    /// `entity-models.json` gives it (`minecraft:zombie#main`,
    /// `minecraft:player#main`). The tree is the caller's own copy: bake it
    /// once, as a renderer does, and set its parts' poses each frame. None
    /// for a layer neither has. A vanilla layer no mob has (a player's, a
    /// chest's) is read from the resources each call, so slow. API
    /// @API:model_layers@.
    pub(super) fn bake_layer(&self, layer: &str) -> Option<ModelPart> {
        if let Some(definition) = model_layers::registered(layer) {
            return Some(definition.bake_root());
        }
        let key = layer.strip_prefix("minecraft:")?;
        if let Some(part) = self.res.mob_types().values().find_map(|t| t.layer(key)) {
            return Some(model_layers::from_part(part));
        }
        let models = horizon_client::mobs::EntityModelDocument::load(&self.vanilla_root()).ok()?;
        models
            .model(layer)
            .map(|part| model_layers::from_part(&part))
    }

    /// Draws `stack` under `draw`'s pose as an item is drawn in the world
    /// (`ItemModelResolver.updateForTopItem` and `ItemStackRenderState.submit`), centred on the
    /// pose's origin, in its model's `display` transform: `Fixed` as a
    /// campfire's or an item frame's, `Ground` as a dropped item's. `seed`
    /// picks among random models (a campfire passes its slot plus its
    /// position's hash). `owner_yaw` makes the block entity the item's
    /// owner (`ItemOwner`), at the block's centre and turned that many
    /// degrees (`getVisualRotationYInDegrees`), as a shelf is: a compass on
    /// it points to its target from there. None draws it with no owner, as
    /// a campfire does. False for an empty stack or one with no model. The
    /// client's copy of a block entity has no item slots (`entity.items` is
    /// empty there): send the stacks you draw in
    /// `native_block_entity_update_tag` and read them from `entity.nbt`.
    pub(super) fn native_draw_item(
        &self,
        draw: &mut BlockEntityDraw,
        stack: &ItemStack,
        display: DisplayContext,
        owner_yaw: Option<f32>,
        seed: i32,
    ) -> bool {
        // ShelfBlockEntity.position(): Vec3.atCenterOf(getBlockPos()).
        let owner = owner_yaw
            .map(|yaw| super::item_draw::owner_at(draw.block.map(|c| f64::from(c) + 0.5), yaw, ""));
        let item = self.resolve_item(stack, display, owner.as_ref(), seed);
        if item.is_empty() {
            return false;
        }
        let pose = draw.pose();
        self.submit_item_world(&item, pose, draw.light, &mut draw.vertices);
        true
    }

    /// Property `key` of block state `state` (a machine's `facing`, from the
    /// `state` `native_block_entity_submit` gets), if it has one: no lookup in
    /// the world, so cheap each frame.
    pub(super) fn block_state_property(&self, state: BlockStateId, key: &str) -> Option<&str> {
        self.pack
            .assets
            .registry
            .state(state)?
            .properties
            .get(key)
            .map(String::as_str)
    }
    /// The block `state` is a state of: its name, as `GameLevel`'s helper of
    /// the same name gives it for the hooks that get a state in the world.
    pub(super) fn native_state_block(&self, state: BlockStateId) -> Option<&str> {
        self.pack.assets.registry.state(state).map(|s| &*s.name)
    }
}

/// `ModelPart.render`: `part`'s faces under its own pose
/// (`translateAndRotate`), then its children under theirs.
fn draw_model_part(draw: &mut BlockEntityDraw, part: &ModelPart, sprite: Rect, tint: u32) {
    if !part.visible || (part.is_empty() && part.children().next().is_none()) {
        return;
    }
    draw.push();
    draw.apply(part_transform(part));
    if !part.skip_draw {
        for polygon in &part.polygons {
            let corners = polygon.vertices.map(|v| v.pos.map(|c| c / 16.0));
            let uv = polygon.vertices.map(|v| [v.u, v.v]);
            draw.quad(corners, uv, sprite, tint);
        }
    }
    for (_, child) in part.children() {
        draw_model_part(draw, child, sprite, tint);
    }
    draw.pop();
}

/// `ModelPart.translateAndRotate`: to the part's place in blocks, turned
/// about z, then y, then x (`rotationZYX`), then scaled.
fn part_transform(part: &ModelPart) -> Mat4 {
    let mut m = Mat4::from_translation(Vec3::new(part.x, part.y, part.z) / 16.0);
    if part.x_rot != 0.0 || part.y_rot != 0.0 || part.z_rot != 0.0 {
        m *= Mat4::from_quat(Quat::from_euler(
            glam::EulerRot::ZYX,
            part.z_rot,
            part.y_rot,
            part.x_rot,
        ));
    }
    if part.x_scale != 1.0 || part.y_scale != 1.0 || part.z_scale != 1.0 {
        m *= Mat4::from_scale(Vec3::new(part.x_scale, part.y_scale, part.z_scale));
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_client::containers::{ModBlockEntity, ModBlockEntityFields};

    fn draw() -> BlockEntityDraw {
        BlockEntityDraw {
            partial: 0.0,
            game_time: 0,
            animation: 0.0,
            light: 0xF0F0,
            block: [0; 3],
            poses: vec![Mat4::from_translation(Vec3::new(10.0, 0.0, 0.0))],
            lights: diffuse_lights(false),
            vertices: Vec::new(),
            kept: false,
            spins: Vec::new(),
            prepared: false,
            records: Vec::new(),
            glint: false,
        }
    }

    fn sprite() -> Rect {
        Rect {
            u0: 0.5,
            v0: 0.25,
            u1: 0.75,
            v1: 0.5,
            w: 16,
            h: 16,
        }
    }

    /// A quad standing still has its light baked into its colour, as before; one drawn under
    /// `spin` keeps its plain tint and its outward normal (`w = 127`, the shader lights it), and
    /// once turned its normal points where the face does: up turned a quarter about +x faces +z.
    #[test]
    fn a_turning_quad_is_lit_where_it_turns_to() {
        let mut draw = draw();
        let top = [
            [0.0, 1.0, 0.0],
            [0.0, 1.0, 1.0],
            [1.0, 1.0, 1.0],
            [1.0, 1.0, 0.0],
        ];
        let tint = 0x80_40_20;
        draw.quad(top, [[0.0; 2]; 4], sprite(), tint);
        draw.spin([1.0, 0.0, 0.0], [0.5; 3], 90.0, 0.0);
        draw.quad(top, [[0.0; 2]; 4], sprite(), tint);
        let (still, turning) = draw.vertices.split_at(4);
        let lit = shaded(tint, diffuse(Vec3::Y, draw.lights));
        assert!(still.iter().all(|v| v.normal == [0; 4] && v.color == lit));
        assert!(
            turning
                .iter()
                .all(|v| v.normal == [0, 127, 0, 127] && v.color == shaded(tint, 1.0))
        );
        let mut out = Vec::new();
        place_turning(&draw.vertices, &draw.spins, 1.0, Vec3::ZERO, &mut out);
        assert!(out[..4].iter().all(|v| v.normal == [0; 4]));
        assert!(out[4..].iter().all(|v| v.normal == [0, 0, 127, 127]));
    }

    /// `set_glint` marks what is drawn while it is on with the armour glint at the vertices' own
    /// atlas UVs, leaves what came before and after plain, and keeps a glinting model off the
    /// prepared (GPU instance) path, whose copies carry no glint.
    #[test]
    fn a_glinting_quad_shows_the_armour_glint_and_stays_on_the_cpu() {
        let glint = horizon_client::mobs::render::ARMOR_GLINT;
        let mut draw = draw();
        let corners = [
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
        ];
        let uv = [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]];
        draw.quad(corners, uv, sprite(), 0xFFFFFF);
        draw.glint = true;
        draw.quad(corners, uv, sprite(), 0xFFFFFF);
        draw.glint_from(4);
        draw.glint = false;
        draw.quad(corners, uv, sprite(), 0xFFFFFF);
        draw.glint_from(8);
        let (before, rest) = draw.vertices.split_at(4);
        let (glinting, after) = rest.split_at(4);
        assert!(
            before
                .iter()
                .chain(after)
                .all(|v| v.layer & 0xFFFF != glint)
        );
        assert!(
            glinting
                .iter()
                .all(|v| v.layer & 0xFFFF == glint && v.glint_uv == v.uv)
        );
        assert!(
            glinting.iter().any(|v| v.uv != before[0].uv),
            "the UVs differ by corner"
        );

        draw.prepared = true;
        assert!(
            draw.defer_model(0, 1, u32::MAX),
            "a plain model is prepared"
        );
        draw.glint = true;
        assert!(
            !draw.defer_model(0, 1, u32::MAX),
            "a glinting one is drawn on the CPU"
        );
    }

    #[test]
    fn non_finite_quad_submission_leaves_geometry_unchanged() {
        let mut surface = draw();
        let corners = [
            [0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 1.0, 0.0],
            [1.0, 0.0, 0.0],
        ];
        let uv = [[0.0; 2]; 4];
        surface.quad(corners, uv, sprite(), 0xFFFFFF);
        assert_eq!(surface.vertices.len(), 4);
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut bad_corners = corners;
            bad_corners[1][2] = bad;
            surface.quad(bad_corners, uv, sprite(), 0xFFFFFF);
            let mut bad_uv = uv;
            bad_uv[2][1] = bad;
            surface.quad(corners, bad_uv, sprite(), 0xFFFFFF);
        }
        assert_eq!(surface.into_vertices().len(), 4);
    }

    #[test]
    fn prepared_faces_transform_and_preserve_tint_and_emission() {
        use super::super::minecarts::{PreparedModelFace, emit_model_faces};
        let mut quad = bake_flat_face(
            [0.0; 3],
            [16.0; 3],
            [0.0, 0.0, 16.0, 16.0],
            Direction::Up,
            Material {
                sprite: String::new(),
                force_translucent: false,
            },
            0,
        )
        .unwrap();
        quad.positions = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
        ];
        quad.uv = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        quad.light_emission = 12;
        let tinted = PreparedModelFace::new(&quad, sprite());
        quad.tint_index = -1;
        let plain = PreparedModelFace::new(&quad, sprite());
        let pose = Mat4::from_scale_rotation_translation(
            Vec3::new(2.0, 3.0, 4.0),
            Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
            Vec3::new(10.0, 20.0, 30.0),
        );
        let mut out = Vec::new();
        emit_model_faces(
            [(tinted, 0x2030), (plain, 0x2030)],
            pose,
            true,
            |index| (index >= 0).then_some(0x123456),
            &mut out,
        );
        let positions = [
            [10.0, 20.0, 30.0],
            [10.0, 22.0, 30.0],
            [7.0, 22.0, 30.0],
            [7.0, 20.0, 30.0],
        ];
        let uvs = [[0.5, 0.25], [0.75, 0.25], [0.75, 0.5], [0.5, 0.5]];
        for (i, v) in out.iter().enumerate() {
            for axis in 0..3 {
                assert!((v.pos[axis] - positions[i % 4][axis]).abs() < 0.00001);
            }
            assert_eq!(v.uv, uvs[i % 4]);
            assert_eq!(v.normal, [-127, 0, 0, 127]);
            assert_eq!(v.light, 0xC030);
            assert_eq!(v.color, if i < 4 { 0xFF563412 } else { u32::MAX });
        }
        assert_eq!(out.len(), 8);
    }

    fn marker(pos: f32) -> Vertex {
        Vertex {
            pos: [pos, 0.0, 0.0],
            uv: [0.0, 0.0],
            layer: 0,
            color: 0,
            light: 0,
            normal: [0; 4],
            glint_uv: [0.0, 0.0],
        }
    }

    #[test]
    fn prepared_route_stays_cpu_for_either_shader_pack() {
        assert!(super::prepared_route(false, false, Some(4), 4));
        assert!(!super::prepared_route(true, false, Some(4), 4), "iris pack");
        assert!(
            !super::prepared_route(false, true, Some(4), 4),
            "horizon pack"
        );
        assert!(!super::prepared_route(false, false, None, 4));
        assert!(!super::prepared_route(false, false, Some(3), 4));
    }

    #[test]
    fn prepared_models_stay_ordered_and_cpu_inside_the_block_span() {
        use super::super::minecarts::{PreparedModelFace, emit_model_faces};
        let mut quad = bake_flat_face(
            [0.0; 3],
            [16.0; 3],
            [0.0, 0.0, 16.0, 16.0],
            Direction::South,
            Material {
                sprite: String::new(),
                force_translucent: false,
            },
            0,
        )
        .unwrap();
        quad.positions = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
        ];
        quad.uv = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        let face = PreparedModelFace::new(&quad, sprite());
        let slots = vec![Some(vec![face])];
        let mut gpu = draw();
        gpu.prepared = true;
        gpu.light = 0xF030;
        gpu.vertices.extend((0..4).map(|i| marker(i as f32)));
        let span = gpu.vertices.len();
        assert!(gpu.defer_model(0, 3, 0xFF80_C040));
        gpu.vertices.extend((0..4).map(|i| marker(10.0 + i as f32)));
        let origin = DVec3::new(8_000_000.5, 70.0, -4_000_000.25);
        let camera = DVec3::new(8_000_000.0, 70.2, -4_000_000.0);
        let mut instances = Vec::new();
        gpu.push_instances(origin, camera, &mut instances);
        assert_eq!(instances.len(), 1);
        assert_eq!(instances[0].cpu_vertices, span as u32);
        assert_eq!(gpu.vertices.len(), 8, "a prepared copy is not in the span");
        assert!((0..4).all(|i| gpu.vertices[i].pos[0] < 4.0));
        assert!((4..8).all(|i| gpu.vertices[i].pos[0] >= 10.0));

        let mut cpu = draw();
        cpu.prepared = false;
        assert!(
            !cpu.defer_model(0, 3, 0xFF80_C040),
            "packs, gui and mobs stay on the cpu"
        );
        cpu.prepared = true;
        cpu.vertices.extend((0..4).map(|i| marker(i as f32)));
        assert!(cpu.defer_model(0, 3, 0xFF80_C040));
        let pose = cpu.records[0].pose;
        cpu.spin([0.0, 1.0, 0.0], [0.5; 3], 12.0, 0.0);
        cpu.bake_recorded(&slots);
        let mut expected = Vec::new();
        emit_model_faces(
            [(face, cpu.light)],
            pose,
            true,
            |index| (index >= 0).then_some(0xFF80_C040),
            &mut expected,
        );
        assert_eq!(cpu.vertices.len(), 4 + expected.len());
        assert_eq!(cpu.spins[0].0, 4 + expected.len());
        for (got, want) in cpu.vertices[4..].iter().zip(&expected) {
            assert_eq!(got.pos, want.pos);
            assert_eq!(got.uv, want.uv);
            assert_eq!(got.color, want.color);
            assert_eq!(got.light, want.light);
            assert_eq!(got.normal, want.normal);
        }
    }

    /// Each mod block is asked once, whatever its number of states; vanilla blocks never are;
    /// an answer that isn't finite and above 0 keeps the default; the gather reaches the
    /// furthest.
    #[test]
    fn view_distances_are_asked_once_per_mod_block() {
        let states = [
            (1, "minecraft:stone"),
            (2, "mymod:beam"),
            (3, "mymod:beam"),
            (4, "mymod:screw"),
            (5, "mymod:gear"),
        ];
        let mut asked = Vec::new();
        let distances = ViewDistances::of_states(states.into_iter(), |block| {
            asked.push(block.to_owned());
            match block {
                "mymod:beam" => 256.0,
                "mymod:screw" => f64::NAN,
                _ => VIEW_DISTANCE,
            }
        });
        assert_eq!(asked, ["mymod:beam", "mymod:screw", "mymod:gear"]);
        assert_eq!(distances.of(2), 256.0);
        assert_eq!(distances.of(3), 256.0);
        assert_eq!(distances.of(4), VIEW_DISTANCE);
        assert_eq!(distances.of(5), VIEW_DISTANCE);
        assert_eq!(distances.of(1), VIEW_DISTANCE);
        assert_eq!(distances.furthest, 256.0);
        let none = ViewDistances::of_states(std::iter::empty(), |_| unreachable!());
        assert_eq!(none.furthest, VIEW_DISTANCE);
    }

    #[test]
    fn the_pose_stack_turns_about_its_pivot_and_pops_back() {
        let mut d = draw();
        d.push();
        d.rotate_about([0.0, 1.0, 0.0], 90.0, [0.5, 0.5, 0.5]);
        // (1, 0, 0.5) turns a quarter about the block's centre to (0.5, 0, 0).
        let p = d.pose().transform_point3(Vec3::new(1.0, 0.0, 0.5));
        assert!(p.abs_diff_eq(Vec3::new(10.5, 0.0, 0.0), 1e-5), "{p}");
        d.pop();
        d.pop();
        // Popping past the block's own pose keeps it.
        let p = d.pose().transform_point3(Vec3::ZERO);
        assert_eq!(p, Vec3::new(10.0, 0.0, 0.0));
        d.translate([0.0, 2.0, 0.0]);
        d.scale([2.0, 2.0, 2.0]);
        let p = d.pose().transform_point3(Vec3::ONE);
        assert_eq!(p, Vec3::new(12.0, 4.0, 2.0));
    }

    /// An arm a block east of the frame's origin, turned a quarter about z,
    /// with a hand a block below its pivot: `translateAndRotate` turns each
    /// part about its own pivot, then moves it, and a child goes with its
    /// parent. Expected corners are worked out by hand from JOML's
    /// `rotationZYX` (a right-handed quarter turn takes +x to +y).
    #[test]
    fn a_model_part_draws_turned_about_its_pivot_and_carries_its_children() {
        use horizon_core::geometry::Direction as Face;
        use mod_api::{CubeListBuilder, LayerDefinition, MeshDefinition, PartPose};
        let mut mesh = MeshDefinition::new();
        let root = mesh.root();
        let cube = |face| CubeListBuilder::create().add_box_faces([0.0; 3], [16.0; 3], &[face]);
        let arm = mesh.add_or_replace_child(
            root,
            "arm",
            cube(Face::South),
            PartPose::offset_and_rotation(16.0, 0.0, 0.0, 0.0, 0.0, std::f32::consts::FRAC_PI_2),
        );
        mesh.add_or_replace_child(
            arm,
            "hand",
            cube(Face::North),
            PartPose::offset(0.0, 16.0, 0.0),
        );
        let mut model = LayerDefinition::create(mesh, 64, 64).bake_root();
        let drawn = |model: &ModelPart| {
            let mut d = draw();
            draw_model_part(&mut d, model, sprite(), 0xFF_FFFF);
            d.into_vertices()
        };
        let near = |v: &Vertex, at: [f32; 3]| {
            assert!(
                Vec3::from(v.pos).abs_diff_eq(Vec3::from(at), 1e-5),
                "{:?} not {at:?}",
                v.pos
            );
        };

        let all = drawn(&model);
        assert_eq!(all.len(), 8);
        // The arm's south face, (0, 0, 1) (1, 0, 1) (1, 1, 1) (0, 1, 1) in
        // its frame, turned and moved a block east, then the frame's 10.
        for (v, at) in all.iter().zip([
            [11.0, 0.0, 1.0],
            [11.0, 1.0, 1.0],
            [10.0, 1.0, 1.0],
            [10.0, 0.0, 1.0],
        ]) {
            near(v, at);
        }
        // Its net's last strip, 48 to 64 across and 16 to 32 down, in the sprite.
        assert_eq!(all[0].uv, [0.75, 0.3125]);
        // The hand's north face starts at its (1, 0, 0), the arm's (1, 1, 0).
        near(&all[4], [10.0, 1.0, 0.0]);
        near(&all[5], [10.0, 0.0, 0.0]);

        let arm = model.get_child_mut("arm").unwrap();
        arm.skip_draw = true;
        let hand_only = drawn(&model);
        assert_eq!(hand_only.len(), 4);
        near(&hand_only[0], [10.0, 1.0, 0.0]);
        model.get_child_mut("arm").unwrap().visible = false;
        assert!(drawn(&model).is_empty());
    }

    #[test]
    fn a_quad_lands_in_its_sprite_lit_and_shaded() {
        let mut d = draw();
        // An upward face: full brightness under vanilla's level lights is
        // below 1 (two lights), so the colour is shaded but opaque.
        d.quad(
            [
                [0.0, 1.0, 0.0],
                [0.0, 1.0, 1.0],
                [1.0, 1.0, 1.0],
                [1.0, 1.0, 0.0],
            ],
            [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]],
            sprite(),
            0xFFFFFF,
        );
        assert_eq!(d.vertices.len(), 4);
        let v = d.vertices[2];
        assert_eq!(v.pos, [11.0, 1.0, 1.0]);
        assert_eq!(v.uv, [0.75, 0.5]);
        assert_eq!(v.light, 0xF0F0);
        let up = diffuse(Vec3::Y, diffuse_lights(false));
        assert_eq!(v.color, shaded(0xFFFFFF, up));
        assert_eq!(v.color >> 24, 0xFF);
    }

    /// A frustum that sees nothing.
    struct Blind;
    impl Cull for Blind {
        fn intersects(&self, _: Vec3, _: Vec3) -> bool {
            false
        }
        fn contains(&self, _: Vec3, _: Vec3) -> bool {
            false
        }
    }

    #[test]
    fn infinite_bounds_and_frames_without_a_frustum_are_never_culled() {
        let origin = Vec3::new(1.0e6, 0.0, 0.0);
        let infinite = [f32::NEG_INFINITY, 0.0, 0.0, f32::INFINITY, 1.0, 1.0];
        assert!(!in_frustum(Some(&Blind), origin, DEFAULT_BOUNDS));
        assert!(in_frustum(Some(&Blind), origin, infinite));
        assert!(in_frustum(None::<&Blind>, origin, DEFAULT_BOUNDS));
    }

    #[test]
    fn a_tint_keeps_its_channels_in_vertex_order() {
        // The vertex colour is RGBA8 read little-endian: red in the low byte.
        assert_eq!(shaded(0x10_20_30, 1.0), 0xFF_30_20_10);
    }

    fn machine() -> ModRevision {
        ModBlockEntity::new("mymod:machine".into(), Default::default()).revision()
    }

    fn vertex(x: f32) -> Vertex {
        Vertex {
            pos: [x, 0.0, 0.0],
            ..bytemuck::Zeroable::zeroed()
        }
    }

    const KEY: KeptKey = KeptKey {
        dim: Dim::Overworld,
        state: 7,
        light: 0xF0F0,
        glyphs: 0,
    };

    /// A part drawn after `spin` turns about its pivot by the animation clock
    /// (90 degrees a tick about +y takes +x to -z, by the right
    /// hand), its normal with it; what is drawn after `still` and before the
    /// spin stays; all of it is moved by the origin.
    #[test]
    fn a_spinning_part_turns_with_the_animation_clock_and_the_rest_stays() {
        let mut draw = draw();
        let at = |x: f32, y: f32, z: f32, normal: [i8; 4]| Vertex {
            pos: [x, y, z],
            normal,
            ..bytemuck::Zeroable::zeroed()
        };
        draw.vertices.push(at(1.0, 0.5, 0.5, [0; 4]));
        draw.spin([0.0, 1.0, 0.0], [0.5, 0.5, 0.5], 90.0, 0.0);
        draw.vertices.push(at(1.0, 0.5, 0.5, [127, 0, 0, 127]));
        draw.still();
        draw.vertices.push(at(0.0, 0.0, 0.0, [0; 4]));
        let origin = Vec3::new(10.0, 0.0, 0.0);
        let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4);
        // A tick and a half: 135 degrees.
        let mut out = Vec::new();
        place_turning(&draw.vertices, &draw.spins, 1.5, origin, &mut out);
        assert!(close(out[0].pos, [11.0, 0.5, 0.5]), "{:?}", out[0].pos);
        let h = 0.5 * std::f32::consts::FRAC_1_SQRT_2;
        assert!(
            close(out[1].pos, [10.5 - h, 0.5, 0.5 - h]),
            "{:?}",
            out[1].pos
        );
        assert!(close(out[2].pos, [10.0, 0.0, 0.0]), "{:?}", out[2].pos);
        // One tick: a quarter turn, +x to -z, the normal along.
        out.clear();
        place_turning(&draw.vertices, &draw.spins, 1.0, origin, &mut out);
        assert!(close(out[1].pos, [10.5, 0.5, 0.0]), "{:?}", out[1].pos);
        assert_eq!(out[1].normal, [0, 0, -127, 127]);
        // Four ticks: all the way round, and a long session's late clock is no
        // less exact.
        out.clear();
        place_turning(
            &draw.vertices,
            &draw.spins,
            4_000_000_000.0,
            origin,
            &mut out,
        );
        assert!(close(out[1].pos, [11.0, 0.5, 0.5]), "{:?}", out[1].pos);
    }

    #[test]
    fn kept_geometry_is_drawn_again_until_what_it_was_drawn_with_changes() {
        let mut kept = KeptGeometry::default();
        let pos = [1, 2, 3];
        let mut entity = ModBlockEntity::new(
            "mymod:machine".into(),
            ModBlockEntityFields {
                data: vec![0],
                ..Default::default()
            },
        );
        let drawn = entity.revision();
        kept.keep(
            pos,
            KEY,
            drawn,
            DEFAULT_BOUNDS,
            &[vertex(0.5)],
            Vec::new(),
            0,
        );
        let entry = kept.get(pos, KEY, entity.revision(), 1).expect("kept");
        assert_eq!(entry.vertices.len(), 1);
        assert_eq!(entry.vertices[0].pos, [0.5, 0.0, 0.0]);
        assert_eq!(entry.bounds, DEFAULT_BOUNDS);
        // New data from the server, another state, light or dimension, or
        // another position: none of them is the kept geometry.
        entity.data[0] = 1;
        assert!(kept.get(pos, KEY, entity.revision(), 1).is_none());
        for changed in [
            KeptKey { state: 8, ..KEY },
            KeptKey {
                light: 0x00F0,
                ..KEY
            },
            KeptKey {
                dim: Dim::Nether,
                ..KEY
            },
            KeptKey { glyphs: 1, ..KEY },
        ] {
            assert!(kept.get(pos, changed, drawn, 1).is_none());
        }
        assert!(kept.get([1, 2, 4], KEY, drawn, 1).is_none());
        // Another block entity in its place, as the old one was: not it.
        let replaced = ModBlockEntity::new(
            "mymod:machine".into(),
            ModBlockEntityFields {
                data: vec![0],
                ..Default::default()
            },
        );
        assert!(kept.get(pos, KEY, replaced.revision(), 1).is_none());
        // Drawn again and kept with the new data, it replaces the old.
        kept.keep(
            pos,
            KEY,
            entity.revision(),
            DEFAULT_BOUNDS,
            &[vertex(0.25)],
            Vec::new(),
            2,
        );
        assert!(kept.get(pos, KEY, drawn, 2).is_none());
        let entry = kept
            .get(pos, KEY, entity.revision(), 2)
            .expect("kept again");
        assert_eq!(entry.vertices[0].pos, [0.25, 0.0, 0.0]);
        // Drawn without keeping: forgotten.
        kept.forget(pos);
        assert!(kept.get(pos, KEY, entity.revision(), 3).is_none());
    }

    #[test]
    fn kept_geometry_out_of_view_for_its_ticks_is_swept() {
        let mut kept = KeptGeometry::default();
        let (seen, gone) = ([0, 0, 0], [5, 0, 0]);
        let m = machine();
        kept.keep(seen, KEY, m, DEFAULT_BOUNDS, &[vertex(0.0)], Vec::new(), 0);
        kept.keep(gone, KEY, m, DEFAULT_BOUNDS, &[vertex(0.0)], Vec::new(), 0);
        kept.get(gone, KEY, m, 50);
        // A sweep at 100 keeps both: each was drawn in the last 100 ticks.
        kept.sweep(100);
        assert!(kept.entries.contains_key(&gone));
        assert!(kept.entries.contains_key(&seen));
        kept.get(seen, KEY, m, 150);
        // At 199 no sweep is due yet; at 200 the one last drawn at 50 goes.
        kept.sweep(199);
        assert!(kept.entries.contains_key(&gone));
        kept.sweep(200);
        assert!(!kept.entries.contains_key(&gone));
        assert!(kept.get(seen, KEY, m, 200).is_some());
    }
}
