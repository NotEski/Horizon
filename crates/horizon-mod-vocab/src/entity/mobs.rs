//! Moved here from the game so mods can name it.
#[allow(unused_imports)]
use crate::*;
/// `PathComputationType`: what a path is computed for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
// exhaustive: a closed set the game matches without a wildcard
#[derive(horizon_mod_api_macros::Wire)]
pub enum PathComputationType {
    Land,
    Water,
    Air,
}
impl PathComputationType {
    /// Every kind, in vanilla's order.
    pub const ALL: [Self; 3] = [Self::Land, Self::Water, Self::Air];
}
/// `PathType`: what a pathfinding node is for a mob, each with a default
/// malus a mob may override (`Mob.setPathfindingMalus`). Vanilla 26.3's set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
// exhaustive: a closed set the game matches without a wildcard
#[derive(horizon_mod_api_macros::Wire)]
pub enum PathType {
    Blocked,
    Open,
    Walkable,
    WalkableDoor,
    Trapdoor,
    PowderSnow,
    OnTopOfPowderSnow,
    Fence,
    Lava,
    Water,
    WaterBorder,
    Rail,
    UnpassableRail,
    FireInNeighbor,
    Fire,
    DamagingInNeighbor,
    Damaging,
    DoorOpen,
    DoorWoodClosed,
    DoorIronClosed,
    Breach,
    Leaves,
    StickyHoney,
    Cocoa,
    DamageCautious,
    OnTopOfTrapdoor,
    BigMobsCloseToDanger,
}
impl PathType {
    /// How many kinds there are: the length of a per-kind table.
    pub const COUNT: usize = 27;
    /// Every kind, in declaration order: `ALL[kind as usize] == kind`.
    pub const ALL: [Self; Self::COUNT] = [
        Self::Blocked,
        Self::Open,
        Self::Walkable,
        Self::WalkableDoor,
        Self::Trapdoor,
        Self::PowderSnow,
        Self::OnTopOfPowderSnow,
        Self::Fence,
        Self::Lava,
        Self::Water,
        Self::WaterBorder,
        Self::Rail,
        Self::UnpassableRail,
        Self::FireInNeighbor,
        Self::Fire,
        Self::DamagingInNeighbor,
        Self::Damaging,
        Self::DoorOpen,
        Self::DoorWoodClosed,
        Self::DoorIronClosed,
        Self::Breach,
        Self::Leaves,
        Self::StickyHoney,
        Self::Cocoa,
        Self::DamageCautious,
        Self::OnTopOfTrapdoor,
        Self::BigMobsCloseToDanger,
    ];
    /// The vanilla `PathType` constant `name` names, as the block data writes
    /// it (`"WATER"`); an unknown name is `Blocked`.
    pub fn from_name(name: &str) -> Self {
        match name {
            "OPEN" => Self::Open,
            "WALKABLE" => Self::Walkable,
            "WALKABLE_DOOR" => Self::WalkableDoor,
            "TRAPDOOR" => Self::Trapdoor,
            "POWDER_SNOW" => Self::PowderSnow,
            "ON_TOP_OF_POWDER_SNOW" => Self::OnTopOfPowderSnow,
            "FENCE" => Self::Fence,
            "LAVA" => Self::Lava,
            "WATER" => Self::Water,
            "WATER_BORDER" => Self::WaterBorder,
            "RAIL" => Self::Rail,
            "UNPASSABLE_RAIL" => Self::UnpassableRail,
            "FIRE_IN_NEIGHBOR" => Self::FireInNeighbor,
            "FIRE" => Self::Fire,
            "DAMAGING_IN_NEIGHBOR" => Self::DamagingInNeighbor,
            "DAMAGING" => Self::Damaging,
            "DOOR_OPEN" => Self::DoorOpen,
            "DOOR_WOOD_CLOSED" => Self::DoorWoodClosed,
            "DOOR_IRON_CLOSED" => Self::DoorIronClosed,
            "BREACH" => Self::Breach,
            "LEAVES" => Self::Leaves,
            "STICKY_HONEY" => Self::StickyHoney,
            "COCOA" => Self::Cocoa,
            "DAMAGE_CAUTIOUS" => Self::DamageCautious,
            "ON_TOP_OF_TRAPDOOR" => Self::OnTopOfTrapdoor,
            "BIG_MOBS_CLOSE_TO_DANGER" => Self::BigMobsCloseToDanger,
            _ => Self::Blocked,
        }
    }
    /// PathType's default malus.
    pub fn malus(self) -> f32 {
        match self {
            Self::Blocked | Self::PowderSnow | Self::Fence | Self::Lava | Self::UnpassableRail => {
                -1.0
            }
            Self::Damaging | Self::DoorWoodClosed | Self::DoorIronClosed | Self::Leaves => -1.0,
            Self::Water
            | Self::WaterBorder
            | Self::FireInNeighbor
            | Self::DamagingInNeighbor
            | Self::StickyHoney => 8.0,
            Self::Fire => 16.0,
            Self::Breach | Self::BigMobsCloseToDanger => 4.0,
            _ => 0.0,
        }
    }
}
/// Why a path a mod computed was not taken ([`crate::MobRef::move_to_path`] and
/// [`crate::GoalContext::move_to_path`]). `NotFinite` and `Unavailable` leave
/// navigation unchanged; `Empty` leaves no path in progress. [`PathNode`]
/// coordinates are never refused for being large: extreme finite ones are
/// classified and followed with saturating block arithmetic, so only the
/// reasons below refuse a path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
#[derive(horizon_mod_api_macros::Wire)]
pub enum MoveToPathError {
    /// A node coordinate or the speed is NaN or infinite.
    NotFinite,
    /// No mob stands behind the handle: a stale handle, one of another world
    /// or dimension, a player, the dragon (which flies by its phase and keeps
    /// no navigation), a mob taken out for ticking, or a client that does not
    /// know the entity. A goal tick's own mob is always there. This is the default refusal.
    #[default]
    Unavailable,
    /// The path had no node left to follow: an empty node list, or a path the
    /// trim cut at its first node.
    Empty,
}

impl crate::NoBackend for MoveToPathError {
    /// No game: no mob stands behind the handle.
    fn no_backend() -> Self {
        Self::Unavailable
    }
}

/// One node of a path a mod computed, as [`crate::MobRef::move_to_path`] and
/// [`crate::GoalContext::move_to_path`] take it: the block position the mob
/// should walk to. Each coordinate is floored to its block, as vanilla's
/// `BlockPos.containing` does, and a coordinate outside the `i32` range
/// saturates there. The mod does not give the node's [`PathType`]: the engine
/// classifies it on submit. Coordinates only have to be finite; an unloaded
/// position or one outside the world is not refused or clamped, and an extreme
/// finite one is followed with saturating block arithmetic rather than
/// refused.
#[derive(Clone, Copy, Debug, Default, PartialEq, horizon_mod_api_macros::Wire)]
// exhaustive: plain coordinates a mod builds by struct literal; the engine adds nothing to it
pub struct PathNode {
    /// The node's X, in blocks.
    pub x: f64,
    /// The node's Y, in blocks.
    pub y: f64,
    /// The node's Z, in blocks.
    pub z: f64,
}

impl PathNode {
    /// A node at `at`.
    pub fn new(at: [f64; 3]) -> Self {
        Self {
            x: at[0],
            y: at[1],
            z: at[2],
        }
    }
}

/// A flag a mob keeps only in its synched data, set through `entity_set_synched_state`: the
/// pose-like states of the fox, panda, allay, vex and polar bear that vanilla stores in one
/// data value of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[derive(horizon_mod_api_macros::Wire)]
pub enum SynchedState {
    /// `Fox.setSitting`.
    FoxSitting,
    /// `Fox.setCrouching`.
    FoxCrouching,
    /// `Fox.setIsInterested`.
    FoxInterested,
    /// `Fox.setIsPouncing`.
    FoxPouncing,
    /// `Fox.setSleeping`.
    FoxSleeping,
    /// `Fox.setFaceplanted`.
    FoxFaceplanted,
    /// The panda's sneeze flag.
    PandaSneezing,
    /// The panda's rolling flag.
    PandaRolling,
    /// The panda's sitting flag.
    PandaSitting,
    /// `Panda.setOnBack`.
    PandaOnBack,
    /// `Allay.setDancing`.
    AllayDancing,
    /// `Vex.setIsCharging`.
    VexCharging,
    /// `PolarBear.setStanding`.
    PolarBearStanding,
    /// `Axolotl.setPlayingDead`: the axolotl lies still on its side, as after a hit.
    AxolotlPlayingDead,
    /// `Cat.setLying`.
    CatLying,
    /// The panda's eating animation: `Panda.eat`, a bite every five ticks of its counter.
    PandaEating,
    /// `Piglin.setIsDancing`: the celebration dance of a piglin (a brute does not dance).
    PiglinDancing,
    /// `EnderMan.setCreepy` (`DATA_CREEPY`): the open mouth of an angry enderman.
    EndermanCreepy,
    /// `Wolf.setIsInterested` (`DATA_INTERESTED_ID`): the begging head tilt.
    WolfInterested,
}

/// What a sniffer is doing (`Sniffer.State`), the value of [`SynchedValue::SnifferState`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[derive(horizon_mod_api_macros::Wire)]
pub enum SnifferState {
    Idling,
    FeelingHappy,
    Scenting,
    Sniffing,
    Searching,
    Digging,
    Rising,
}

/// The spell an evoker or illusioner is casting (`SpellcasterIllager.IllagerSpell`), the value of
/// [`SynchedValue::SpellcasterSpell`]. `None` is no spell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[derive(horizon_mod_api_macros::Wire)]
pub enum SpellcasterSpell {
    None,
    SummonVex,
    Fangs,
    Wololo,
    Disappear,
    Blindness,
}

/// A value, not a flag, a mob keeps only in its synched data, set through
/// `entity_set_synched_value`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[derive(horizon_mod_api_macros::Wire)]
pub enum SynchedValue {
    /// `Sniffer.setState`: only the data value; the sniffer's own goals go on from it.
    SnifferState(SnifferState),
    /// `SpellcasterIllager.setIsCastingSpell`: the spell the evoker's or illusioner's arms and
    /// particles show.
    SpellcasterSpell(SpellcasterSpell),
    /// `AbstractVillager.setUnhappyCounter`: ticks left of the villager's head shake (vanilla's
    /// `setUnhappy` sets 40); counts down by itself. Negative counts are refused.
    VillagerUnhappyTicks(i32),
}

/// `Pose`: the stance a living entity's box follows (`Entity.setPose`),
/// vanilla 26.3's set. A species' own box reads its state where its
/// `getDefaultDimensions` does; a stance a species never takes answers its
/// standing box.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
// exhaustive: a closed set the game matches without a wildcard
#[derive(horizon_mod_api_macros::Wire)]
pub enum Pose {
    Standing,
    FallFlying,
    Sleeping,
    Swimming,
    SpinAttack,
    Crouching,
    LongJumping,
    Dying,
    Croaking,
    UsingTongue,
    Sitting,
    Roaring,
    Sniffing,
    Emerging,
    Digging,
    Sliding,
    Shooting,
    Inhaling,
}
impl Pose {
    /// The pose the network id (`Pose.id`) names; an unknown id is standing
    /// (`ByIdMap`'s out-of-bounds strategy).
    pub fn from_id(id: i32) -> Self {
        match id {
            1 => Self::FallFlying,
            2 => Self::Sleeping,
            3 => Self::Swimming,
            4 => Self::SpinAttack,
            5 => Self::Crouching,
            6 => Self::LongJumping,
            7 => Self::Dying,
            8 => Self::Croaking,
            9 => Self::UsingTongue,
            10 => Self::Sitting,
            11 => Self::Roaring,
            12 => Self::Sniffing,
            13 => Self::Emerging,
            14 => Self::Digging,
            15 => Self::Sliding,
            16 => Self::Shooting,
            17 => Self::Inhaling,
            _ => Self::Standing,
        }
    }
}
