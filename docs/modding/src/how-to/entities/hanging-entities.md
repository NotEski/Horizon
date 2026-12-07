# Turning hanging entities

You can turn a painting, item frame or glow item frame where it hangs, instead of breaking it and placing a
new one. Both writes are server-only handle methods on `EntityRef`, taking `&mut dyn ServerHost`:

- `set_hanging_direction(host, direction)` is `HangingEntity.setDirection`: only the facing changes, and the yaw,
  pitch and bounds follow from it. Nothing checks that the entity can hang there; the next survival check does,
  as in vanilla. An item frame takes all six directions, a painting only the four horizontal ones. Vanilla's
  `Painting.setDirection` throws on up or down; this API refuses them instead: it returns `false` and changes nothing.
- `set_item_frame_rotation(host, rotation)` is `ItemFrame.setRotation`: the item turns in eighths of a turn, and the
  value wraps modulo 8 as vanilla's does (8 is 0, 13 is 5). Comparators reading the frame update afterwards.

`item_frame_rotation(host)` reads the turn back (`ItemFrame.getRotation`, 0 to 7) and returns `None` for another kind or a stale handle. `hanging_direction(host)` reads the facing back (`HangingEntity.getDirection`) as the `Direction` that `set_hanging_direction` takes, and returns `None` for a stale handle or an entity of another kind. Both writes return `false` for a stale handle or an entity of another kind. Players see the change through entity synchronization, including a painting or frame turned to south.

Both return `false` for a stale handle or an entity of another kind. Players see the change through entity synchronization, including a painting or frame turned to south.

`entity.is_valid(host)` is `Entity.isValid` for any handle: `true` while the entity is in the world and not removed, so a frame or painting that is broken answers `false`, as does a stale handle.

A hanging entity a mod builds before it is spawned (a tree pasted from saved data and `summon`ed) is turned on its compound: `hanging_nbt_direction(kind, nbt)` reads the facing the game would load (`Facing` of a frame, `facing` of a painting; a missing value is down for a frame and south for a painting), `hanging_nbt_set_direction(kind, nbt, direction)` writes it and `hanging_nbt_set_item_rotation(kind, nbt, rotation)` writes a frame's `ItemRotation` (wrapped modulo 8). They return the compound, or `None` for another kind and for a vertical direction on a painting. The `block_pos` a frame or painting hangs on is the mod's to move with the facing.
