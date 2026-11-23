//! `ItemPredicateArgument` evaluation: exact component tests (`=`), all 15
//! vanilla 26.3 `DataComponentPredicates` (`~`), component existence (`comp`
//! and `comp~{}`), `count` pseudo-component/predicate, and nested
//! `ItemPredicate` matching (`container~`, `bundle_contents~`).

use super::{Game, split_top_level};
use horizon_client::{
    command::{
        args::ItemInput,
        item::{DECODED_COMPONENTS, decoded_component_value},
        snbt::parse_fully,
    },
    item_data::{
        component_bool, components_tag, decode_components, effective_components,
        ingredient_components::component_equal, same_component_value,
    },
    items::{ItemStack, Items},
    nbt_path::compare_nbt,
};
use horizon_client_core::registries::Registries;
use horizon_core::nbt::{Compound, JavaString, Tag};
use horizon_items::{item_nbt::item_from_nbt, properties::swing_animation::SwingAnimation};

const MAX_NESTING_DEPTH: usize = 16;

/// Borrowed item catalog, command registries, and tag resolver for evaluating
/// item predicates.
pub(super) struct PredicateEnv<'a> {
    items: &'a Items,
    registries: &'a Registries,
    tag_lookup: &'a dyn Fn(&str, &str) -> Vec<String>,
}

impl<'a> PredicateEnv<'a> {
    fn from_game(game: &'a Game<'_>, tag_lookup: &'a dyn Fn(&str, &str) -> Vec<String>) -> Self {
        Self {
            items: game.items(),
            registries: &game.ui.registries,
            tag_lookup,
        }
    }

    fn item_matches(&self, predicate: &ItemInput, item: &str) -> bool {
        if predicate.any {
            return true;
        }
        if predicate.tag {
            let tag = predicate.id.trim_start_matches("minecraft:");
            return self
                .items
                .item_tags
                .get(tag)
                .or_else(|| self.items.item_tags.get(&predicate.id))
                .is_some_and(|s| {
                    s.contains(item) || s.contains(item.trim_start_matches("minecraft:"))
                });
        }
        predicate.id == item
    }
}

fn canonical_id(raw: &str) -> String {
    horizon_core::identifier::Identifier::parse(raw)
        .map(|id| id.to_string())
        .unwrap_or_else(|_| {
            if raw.contains(':') {
                raw.to_owned()
            } else {
                format!("minecraft:{raw}")
            }
        })
}

fn tag_str(tag: &Tag) -> Option<String> {
    match tag {
        Tag::String(s) => Some(s.to_string_lossy()),
        _ => None,
    }
}

/// Java `Number.intValue` conversion used by `Codec.INT` via `NbtOps`.
fn int_of(tag: &Tag) -> Option<i64> {
    Some(match tag {
        Tag::Byte(v) => i64::from(*v),
        Tag::Short(v) => i64::from(*v),
        Tag::Int(v) => i64::from(*v),
        Tag::Long(v) => i64::from(*v as i32),
        Tag::Float(bits) => i64::from(f32::from_bits(*bits) as i32),
        Tag::Double(bits) => i64::from(f64::from_bits(*bits) as i32),
        _ => return None,
    })
}

/// Java `Number.doubleValue` conversion used by `Codec.DOUBLE` via `NbtOps`.
fn double_of(tag: &Tag) -> Option<f64> {
    Some(match tag {
        Tag::Byte(v) => f64::from(*v),
        Tag::Short(v) => f64::from(*v),
        Tag::Int(v) => f64::from(*v),
        Tag::Long(v) => *v as f64,
        Tag::Float(bits) => f64::from(f32::from_bits(*bits)),
        Tag::Double(bits) => f64::from_bits(*bits),
        _ => return None,
    })
}

/// Java `Number.floatValue` conversion used by `Codec.FLOAT` via `NbtOps`.
fn float_of(tag: &Tag) -> Option<f32> {
    Some(match tag {
        Tag::Byte(v) => f32::from(*v),
        Tag::Short(v) => f32::from(*v),
        Tag::Int(v) => *v as f32,
        Tag::Long(v) => *v as f32,
        Tag::Float(bits) => f32::from_bits(*bits),
        Tag::Double(bits) => f64::from_bits(*bits) as f32,
        _ => return None,
    })
}

fn f32_bits_key(v: f32) -> u32 {
    if v.is_nan() { 0x7fc0_0000 } else { v.to_bits() }
}

fn f64_bits_key(v: f64) -> u64 {
    if v.is_nan() {
        0x7ff8_0000_0000_0000
    } else {
        v.to_bits()
    }
}

/// `MinMaxBounds.Ints.matches`: exact numeric tag or `{min?, max?}`.
pub(super) fn matches_int_bounds(value: i64, bounds: &Tag) -> bool {
    match bounds {
        Tag::Compound(c) => {
            let min = match c.get(&"min".into()) {
                Some(v) => match int_of(v) {
                    Some(n) => Some(n),
                    None => return false,
                },
                None => None,
            };
            let max = match c.get(&"max".into()) {
                Some(v) => match int_of(v) {
                    Some(n) => Some(n),
                    None => return false,
                },
                None => None,
            };
            if let (Some(lo), Some(hi)) = (min, max)
                && lo > hi
            {
                return false;
            }
            min.is_none_or(|lo| value >= lo) && max.is_none_or(|hi| value <= hi)
        }
        other => int_of(other).is_some_and(|exact| value == exact),
    }
}

fn is_any_int_bounds(bounds: &Tag) -> bool {
    matches!(bounds, Tag::Compound(c) if c.get(&"min".into()).is_none() && c.get(&"max".into()).is_none())
}

/// `MinMaxBounds.Doubles.matches`: exact numeric tag or `{min?, max?}`.
fn matches_double_bounds(value: f64, bounds: &Tag) -> bool {
    match bounds {
        Tag::Compound(c) => {
            let min = match c.get(&"min".into()) {
                Some(v) => match double_of(v) {
                    Some(n) => Some(n),
                    None => return false,
                },
                None => None,
            };
            let max = match c.get(&"max".into()) {
                Some(v) => match double_of(v) {
                    Some(n) => Some(n),
                    None => return false,
                },
                None => None,
            };
            if let (Some(lo), Some(hi)) = (min, max)
                && lo > hi
            {
                return false;
            }
            min.is_none_or(|lo| value >= lo) && max.is_none_or(|hi| value <= hi)
        }
        other => double_of(other).is_some_and(|exact| value == exact),
    }
}

/// `HolderSet.contains`: `"#tag"`, `"id"`, or `["id", ...]`.
fn holder_set_matches(env: &PredicateEnv<'_>, registry: &str, set: &Tag, candidate: &str) -> bool {
    let candidate = canonical_id(candidate);
    match set {
        Tag::String(raw) => {
            let text = raw.to_string_lossy();
            if let Some(tag_raw) = text.strip_prefix('#') {
                tag_contains(env, registry, tag_raw, &candidate)
            } else {
                canonical_id(&text) == candidate
            }
        }
        Tag::List(items) => items
            .iter()
            .filter_map(tag_str)
            .any(|id| canonical_id(&id) == candidate),
        Tag::ByteArray(v) if v.is_empty() => false,
        Tag::IntArray(v) if v.is_empty() => false,
        Tag::LongArray(v) if v.is_empty() => false,
        _ => false,
    }
}

fn tag_contains(env: &PredicateEnv<'_>, registry: &str, tag: &str, candidate: &str) -> bool {
    let reg_path = registry.strip_prefix("minecraft:").unwrap_or(registry);
    let cand_short = candidate.strip_prefix("minecraft:").unwrap_or(candidate);
    if reg_path == "item" {
        let short_tag = tag.strip_prefix("minecraft:").unwrap_or(tag);
        let full_tag = canonical_id(tag);
        if env
            .items
            .item_tags
            .get(short_tag)
            .or_else(|| env.items.item_tags.get(&full_tag))
            .is_some_and(|set| set.contains(candidate) || set.contains(cand_short))
        {
            return true;
        }
    }
    (env.tag_lookup)(reg_path, tag)
        .iter()
        .any(|entry| canonical_id(entry) == candidate)
}

/// `CollectionPredicate.test`: `contains`, `count`, and `size`.
fn matches_collection<T>(
    pred: &Tag,
    elements: &[T],
    test_elem: impl Fn(&Tag, &T) -> bool,
) -> bool {
    let Tag::Compound(c) = pred else {
        return false;
    };
    if let Some(contains) = c.get(&"contains".into()) {
        let Some(tests) = list_slice(contains) else {
            return false;
        };
        // `CollectionContentsPredicate.Multiple`: every predicate must match at
        // least one element (a single element may satisfy multiple predicates).
        if !tests
            .iter()
            .all(|p| elements.iter().any(|elem| test_elem(p, elem)))
        {
            return false;
        }
    }
    if let Some(counts) = c.get(&"count".into()) {
        let Some(entries) = list_slice(counts) else {
            return false;
        };
        for entry in entries {
            let Tag::Compound(ec) = entry else {
                return false;
            };
            let (Some(test_p), Some(bound)) = (ec.get(&"test".into()), ec.get(&"count".into()))
            else {
                return false;
            };
            let matched = elements.iter().filter(|e| test_elem(test_p, e)).count() as i64;
            if !matches_int_bounds(matched, bound) {
                return false;
            }
        }
    }
    if let Some(size) = c.get(&"size".into())
        && !matches_int_bounds(elements.len() as i64, size)
    {
        return false;
    }
    true
}

fn list_slice(tag: &Tag) -> Option<&[Tag]> {
    match tag {
        Tag::List(items) => Some(items.as_slice()),
        Tag::ByteArray(v) if v.is_empty() => Some(&[]),
        Tag::IntArray(v) if v.is_empty() => Some(&[]),
        Tag::LongArray(v) if v.is_empty() => Some(&[]),
        _ => None,
    }
}

fn parse_snbt_arg(raw: &str) -> Option<Tag> {
    parse_fully(raw)
        .ok()
        .or_else(|| horizon_core::nbt::parse_snbt(raw).ok().map(|(t, _)| t))
}

/// Evaluate `ItemPredicateArgument` on a live `ItemStack`.
pub(super) fn stack_matches(game: &Game<'_>, predicate: &ItemInput, stack: &ItemStack) -> bool {
    let lookup = |reg: &str, tag: &str| game.tag_entries(reg, tag);
    let env = PredicateEnv::from_game(game, &lookup);
    stack_matches_in(&env, predicate, stack)
}

fn stack_matches_in(env: &PredicateEnv<'_>, predicate: &ItemInput, stack: &ItemStack) -> bool {
    if !env.item_matches(predicate, &stack.item) {
        return false;
    }
    let Some(tests) = predicate.components.as_deref() else {
        return true;
    };
    let inner = tests
        .trim()
        .strip_prefix('[')
        .and_then(|t| t.strip_suffix(']'))
        .unwrap_or("");
    let components = effective_components(stack, env.items.component_defaults.get(&*stack.item));
    let test = |term: &str| -> bool {
        let term = term.trim();
        let (negated, term) = match term.strip_prefix('!') {
            Some(t) => (true, t.trim()),
            None => (false, term),
        };
        let split = term.find(['=', '~']).unwrap_or(term.len());
        let id = canonical_id(term[..split].trim());
        let result = match term[split..].chars().next() {
            Some('=') => {
                let raw = term[split + 1..].trim();
                let Some(want) = parse_snbt_arg(raw) else {
                    return false;
                };
                if id == "minecraft:count" {
                    super::item_count::matches(stack.count, &want)
                } else {
                    match effective_value(env, stack, &components, &id) {
                        Some(have) => exact_component_equals(env, &id, &have, &want, 0),
                        None => false,
                    }
                }
            }
            Some('~') => {
                let raw = term[split + 1..].trim();
                let Some(pred) = parse_snbt_arg(raw) else {
                    return false;
                };
                eval_sub_predicate(env, stack, &components, &id, &pred, 0)
            }
            // `ItemPredicateArgument.PSEUDO_COMPONENTS`: `count` presenceChecker
            // is always true for any stack (`lambda$static$6 -> true`).
            _ if id == "minecraft:count" => true,
            _ => component_present_in(env, stack, &id),
        };
        result != negated
    };
    split_top_level(inner, ',')
        .iter()
        .filter(|t| !t.trim().is_empty())
        .all(|term| split_top_level(term, '|').iter().any(|alt| test(alt)))
}

fn component_present_in(env: &PredicateEnv<'_>, stack: &ItemStack, id: &str) -> bool {
    if let Some(patch) = components_tag(stack.damage, stack.data()) {
        if patch.get(&format!("!{id}")).is_some() {
            return false;
        }
        if patch.get(id).is_some() {
            return true;
        }
    }
    if env
        .items
        .component_defaults
        .get(&*stack.item)
        .is_some_and(|proto| proto.contains_key(&JavaString::from(id)))
    {
        return true;
    }
    env.items
        .get(&stack.item)
        .is_some_and(|item| item.components.iter().any(|key| key == id))
}

fn effective_value(
    env: &PredicateEnv<'_>,
    stack: &ItemStack,
    components: &Compound,
    id: &str,
) -> Option<Tag> {
    if let Some(v) = components.get(&JavaString::from(id)) {
        return Some(v.clone());
    }
    // Minimal test harnesses without `component_defaults` may still know
    // `minecraft:damage` via `item.components`.
    if id == "minecraft:damage" && component_present_in(env, stack, id) {
        return Some(Tag::Int(stack.damage as i32));
    }
    None
}

// ---- Sub-predicates (`~`, vanilla 26.3 DataComponentPredicates) -----------

fn eval_sub_predicate(
    env: &PredicateEnv<'_>,
    stack: &ItemStack,
    components: &Compound,
    id: &str,
    pred: &Tag,
    depth: usize,
) -> bool {
    if depth > MAX_NESTING_DEPTH {
        return false;
    }
    match id {
        "minecraft:count" => super::item_count::matches(stack.count, pred),
        // `CustomDataPredicate` -> `NbtPredicate.matches(DataComponentGetter)`:
        // `getter.getOrDefault(DataComponents.CUSTOM_DATA, CustomData.EMPTY).matchedBy(tag)`.
        "minecraft:custom_data" => {
            let pattern = match pred {
                Tag::Compound(_) => pred.clone(),
                Tag::String(s) => match parse_fully(&s.to_string_lossy()) {
                    Ok(c @ Tag::Compound(_)) => c,
                    _ => return false,
                },
                _ => return false,
            };
            let actual = components
                .get(&"minecraft:custom_data".into())
                .cloned()
                .unwrap_or_else(|| Tag::Compound(Compound::new()));
            compare_nbt(&pattern, Some(&actual))
        }
        // `DamagePredicate.matches(DataComponentGetter)`:
        // requires `DAMAGE` present; `maxDamage = getOrDefault(MAX_DAMAGE, 0)`;
        // checks `durability.matches(maxDamage - damage)` and `damage.matches(damage)`.
        "minecraft:damage" => {
            let Tag::Compound(c) = pred else {
                return false;
            };
            let Some(damage_tag) = effective_value(env, stack, components, "minecraft:damage")
            else {
                return false;
            };
            let Some(damage) = int_of(&damage_tag) else {
                return false;
            };
            let max_damage = match components.get(&"minecraft:max_damage".into()) {
                Some(v) => int_of(v).unwrap_or(0),
                None => {
                    if component_present_in(env, stack, "minecraft:max_damage") {
                        env.items
                            .get(&stack.item)
                            .map_or(0, |item| i64::from(item.max_damage))
                    } else {
                        0
                    }
                }
            };
            let durability = max_damage - damage;
            c.get(&"durability".into())
                .is_none_or(|b| matches_int_bounds(durability, b))
                && c.get(&"damage".into())
                    .is_none_or(|b| matches_int_bounds(damage, b))
        }
        // `EnchantmentsPredicate$Enchantments` / `StoredEnchantments`:
        // `SingleComponentItemPredicate` (component must exist), then every
        // `EnchantmentPredicate` in the list must be `containedIn(enchantments)`.
        "minecraft:enchantments" | "minecraft:stored_enchantments" => {
            let Some(have) = effective_value(env, stack, components, id) else {
                return false;
            };
            let Some(entries) = list_slice(pred) else {
                return false;
            };
            let levels = extract_enchantment_levels(&have);
            entries
                .iter()
                .all(|ep| matches_enchantment_predicate(env, ep, &levels))
        }
        // `PotionsPredicate` (26.3): `{potions?: HolderSet<Potion>, effects?: CollectionPredicate}`.
        "minecraft:potion_contents" => {
            let Some(have) = effective_value(env, stack, components, id) else {
                return false;
            };
            matches_potions_predicate(env, pred, &have)
        }
        // `ContainerPredicate`: `{items?: CollectionPredicate<ItemPredicate>}` over nonEmptyItems.
        "minecraft:container" => {
            let Some(have) = effective_value(env, stack, components, id) else {
                return false;
            };
            let Tag::Compound(c) = pred else {
                return false;
            };
            let Some(items_pred) = c.get(&"items".into()) else {
                return true;
            };
            let items = extract_container_items(&have);
            matches_collection(items_pred, &items, |ip, item_stack| {
                matches_item_predicate_nbt(env, ip, item_stack, depth + 1)
            })
        }
        // `BundlePredicate`: `{items?: CollectionPredicate<ItemPredicate>}` over bundle items.
        "minecraft:bundle_contents" => {
            let Some(have) = effective_value(env, stack, components, id) else {
                return false;
            };
            let Tag::Compound(c) = pred else {
                return false;
            };
            let Some(items_pred) = c.get(&"items".into()) else {
                return true;
            };
            let items = extract_bundle_items(&have);
            matches_collection(items_pred, &items, |ip, item_stack| {
                matches_item_predicate_nbt(env, ip, item_stack, depth + 1)
            })
        }
        // `FireworkExplosionPredicate`: `{shape?, has_twinkle?, has_trail?}`.
        "minecraft:firework_explosion" => {
            let Some(have) = effective_value(env, stack, components, id) else {
                return false;
            };
            matches_firework_explosion_predicate(pred, &have)
        }
        // `FireworksPredicate`: `{explosions?: CollectionPredicate, flight_duration?: Ints}`.
        "minecraft:fireworks" => {
            let Some(have) = effective_value(env, stack, components, id) else {
                return false;
            };
            let (Tag::Compound(pc), Tag::Compound(hc)) = (pred, &have) else {
                return false;
            };
            let flight = hc
                .get(&"flight_duration".into())
                .and_then(int_of)
                .unwrap_or(0);
            let explosions = hc
                .get(&"explosions".into())
                .and_then(list_slice)
                .unwrap_or(&[]);
            pc.get(&"explosions".into()).is_none_or(|ep| {
                matches_collection(ep, explosions, matches_firework_explosion_predicate)
            }) && pc
                .get(&"flight_duration".into())
                .is_none_or(|b| matches_int_bounds(flight, b))
        }
        // `WritableBookPredicate`: `{pages?: CollectionPredicate<String>}` against raw page text.
        "minecraft:writable_book_content" => {
            let Some(have) = effective_value(env, stack, components, id) else {
                return false;
            };
            let (Tag::Compound(pc), Tag::Compound(hc)) = (pred, &have) else {
                return false;
            };
            let Some(pages_pred) = pc.get(&"pages".into()) else {
                return true;
            };
            let pages: Vec<String> = hc
                .get(&"pages".into())
                .and_then(list_slice)
                .unwrap_or(&[])
                .iter()
                .filter_map(filterable_raw_str)
                .collect();
            matches_collection(pages_pred, &pages, |want, raw| {
                tag_str(want).is_some_and(|w| w == *raw)
            })
        }
        // `WrittenBookPredicate`: `{pages?, author?, title?, generation?, resolved?}`.
        "minecraft:written_book_content" => {
            let Some(have) = effective_value(env, stack, components, id) else {
                return false;
            };
            let (Tag::Compound(pc), Tag::Compound(hc)) = (pred, &have) else {
                return false;
            };
            if let Some(want_author) = pc.get(&"author".into()) {
                let have_author = hc.get(&"author".into()).and_then(tag_str);
                if tag_str(want_author) != have_author {
                    return false;
                }
            }
            if let Some(want_title) = pc.get(&"title".into()) {
                let have_title = hc.get(&"title".into()).and_then(filterable_raw_str);
                if tag_str(want_title) != have_title {
                    return false;
                }
            }
            let generation = hc.get(&"generation".into()).and_then(int_of).unwrap_or(0);
            if pc
                .get(&"generation".into())
                .is_some_and(|b| !matches_int_bounds(generation, b))
            {
                return false;
            }
            if let Some(want_resolved) = pc.get(&"resolved".into()) {
                let have_resolved = hc
                    .get(&"resolved".into())
                    .and_then(component_bool)
                    .unwrap_or(false);
                if component_bool(want_resolved) != Some(have_resolved) {
                    return false;
                }
            }
            if let Some(pages_pred) = pc.get(&"pages".into()) {
                let pages: Vec<Tag> = hc
                    .get(&"pages".into())
                    .and_then(list_slice)
                    .unwrap_or(&[])
                    .iter()
                    .map(filterable_raw_tag)
                    .collect();
                if !matches_collection(pages_pred, &pages, text_component_equal) {
                    return false;
                }
            }
            true
        }
        // `AttributeModifiersPredicate`: `{modifiers?: CollectionPredicate<EntryPredicate>}`.
        "minecraft:attribute_modifiers" => {
            let Some(have) = effective_value(env, stack, components, id) else {
                return false;
            };
            let Tag::Compound(pc) = pred else {
                return false;
            };
            let Some(mods_pred) = pc.get(&"modifiers".into()) else {
                return true;
            };
            let entries = extract_attribute_modifiers(&have);
            matches_collection(mods_pred, &entries, |ep, entry| {
                matches_attribute_entry_predicate(env, ep, entry)
            })
        }
        // `TrimPredicate`: `{material?: HolderSet<TrimMaterial>, pattern?: HolderSet<TrimPattern>}`.
        "minecraft:trim" => {
            let Some(have) = effective_value(env, stack, components, id) else {
                return false;
            };
            let (Tag::Compound(pc), Tag::Compound(hc)) = (pred, &have) else {
                return false;
            };
            if let Some(mat_set) = pc.get(&"material".into()) {
                let Some(mat) = hc.get(&"material".into()).and_then(tag_str) else {
                    return false;
                };
                if !holder_set_matches(env, "minecraft:trim_material", mat_set, &mat) {
                    return false;
                }
            }
            if let Some(pat_set) = pc.get(&"pattern".into()) {
                let Some(pat) = hc.get(&"pattern".into()).and_then(tag_str) else {
                    return false;
                };
                if !holder_set_matches(env, "minecraft:trim_pattern", pat_set, &pat) {
                    return false;
                }
            }
            true
        }
        // `JukeboxPlayablePredicate`: `{song?: HolderSet<JukeboxSong>}`.
        "minecraft:jukebox_playable" => {
            let Some(have) = effective_value(env, stack, components, id) else {
                return false;
            };
            let Tag::Compound(pc) = pred else {
                return false;
            };
            let Some(song_set) = pc.get(&"song".into()) else {
                return true;
            };
            let song = match &have {
                Tag::String(s) => Some(s.to_string_lossy()),
                Tag::Compound(c) => c.get(&"song".into()).and_then(tag_str),
                _ => None,
            };
            song.is_some_and(|s| holder_set_matches(env, "minecraft:jukebox_song", song_set, &s))
        }
        // `VillagerTypePredicate`: `HolderSet<VillagerType>` directly.
        "minecraft:villager/variant" => {
            let Some(have) = effective_value(env, stack, components, id) else {
                return false;
            };
            tag_str(&have)
                .is_some_and(|v| holder_set_matches(env, "minecraft:villager_type", pred, &v))
        }
        // `ItemPredicateArgument.createComponentExistencePredicate`:
        // any non-predicate `DataComponentType` used with `~{}` checks `stack.has(type)`.
        _ => matches!(pred, Tag::Compound(_)) && component_present_in(env, stack, id),
    }
}

fn extract_enchantment_levels(tag: &Tag) -> Vec<(String, i64)> {
    let Tag::Compound(map) = tag else {
        return Vec::new();
    };
    map.iter()
        .filter_map(|(k, v)| {
            let lvl = int_of(v)?;
            (lvl > 0).then(|| (canonical_id(&k.to_string_lossy()), lvl))
        })
        .collect()
}

/// `EnchantmentPredicate.containedIn(ItemEnchantments)`.
fn matches_enchantment_predicate(
    env: &PredicateEnv<'_>,
    pred: &Tag,
    levels: &[(String, i64)],
) -> bool {
    let Tag::Compound(c) = pred else {
        return false;
    };
    let level_bound = c.get(&"levels".into());
    if let Some(ench_set) = c.get(&"enchantments".into()) {
        return levels.iter().any(|(id, lvl)| {
            *lvl != 0
                && holder_set_matches(env, "minecraft:enchantment", ench_set, id)
                && level_bound.is_none_or(|b| matches_int_bounds(*lvl, b))
        });
    }
    if let Some(bound) = level_bound
        && !is_any_int_bounds(bound)
    {
        return levels
            .iter()
            .any(|(_, lvl)| matches_int_bounds(*lvl, bound));
    }
    !levels.is_empty()
}

struct EffectInstance {
    id: String,
    amplifier: i64,
    duration: i64,
    ambient: bool,
    visible: bool,
}

fn extract_potion_contents(have: &Tag) -> (Option<String>, Vec<EffectInstance>) {
    let (potion_id, custom_list) = match have {
        Tag::String(s) => (Some(canonical_id(&s.to_string_lossy())), None),
        Tag::Compound(c) => (
            c.get(&"potion".into())
                .and_then(tag_str)
                .map(|s| canonical_id(&s)),
            c.get(&"custom_effects".into()).and_then(list_slice),
        ),
        _ => (None, None),
    };
    let mut effects = Vec::new();
    if let Some(pid) = potion_id.as_deref()
        && let Some(def) = horizon_client_core::potions::potion(pid)
    {
        for (eid, dur, amp) in def.effects {
            effects.push(EffectInstance {
                id: canonical_id(eid),
                amplifier: i64::from(*amp),
                duration: i64::from(*dur),
                ambient: false,
                visible: true,
            });
        }
    }
    for entry in custom_list.unwrap_or(&[]) {
        let Tag::Compound(ec) = entry else {
            continue;
        };
        let Some(eid) = ec.get(&"id".into()).and_then(tag_str) else {
            continue;
        };
        effects.push(EffectInstance {
            id: canonical_id(&eid),
            amplifier: ec.get(&"amplifier".into()).and_then(int_of).unwrap_or(0),
            duration: ec.get(&"duration".into()).and_then(int_of).unwrap_or(0),
            ambient: ec
                .get(&"ambient".into())
                .and_then(component_bool)
                .unwrap_or(false),
            visible: ec
                .get(&"show_particles".into())
                .and_then(component_bool)
                .unwrap_or(true),
        });
    }
    (potion_id, effects)
}

fn matches_potions_predicate(env: &PredicateEnv<'_>, pred: &Tag, have: &Tag) -> bool {
    let Tag::Compound(pc) = pred else {
        return false;
    };
    let (potion_id, effects) = extract_potion_contents(have);
    if let Some(potions_set) = pc.get(&"potions".into()) {
        let Some(pid) = potion_id.as_deref() else {
            return false;
        };
        if !holder_set_matches(env, "minecraft:potion", potions_set, pid) {
            return false;
        }
    }
    if let Some(effects_pred) = pc.get(&"effects".into()) {
        return matches_collection(effects_pred, &effects, matches_mob_effects_predicate);
    }
    true
}

/// `MobEffectsPredicate.test(MobEffectInstance)`: looks up `inst.getEffect()` in `effectMap`.
fn matches_mob_effects_predicate(pred: &Tag, inst: &EffectInstance) -> bool {
    let Tag::Compound(map) = pred else {
        return false;
    };
    let Some((_, entry)) = map
        .iter()
        .find(|(k, _)| canonical_id(&k.to_string_lossy()) == inst.id)
    else {
        return false;
    };
    let Tag::Compound(ec) = entry else {
        return false;
    };
    ec.get(&"amplifier".into())
        .is_none_or(|b| matches_int_bounds(inst.amplifier, b))
        && ec
            .get(&"duration".into())
            .is_none_or(|b| matches_int_bounds(inst.duration, b))
        && ec
            .get(&"ambient".into())
            .is_none_or(|b| component_bool(b) == Some(inst.ambient))
        && ec
            .get(&"visible".into())
            .is_none_or(|b| component_bool(b) == Some(inst.visible))
}

fn extract_container_items(have: &Tag) -> Vec<ItemStack> {
    list_slice(have)
        .unwrap_or(&[])
        .iter()
        .filter_map(|entry| {
            let item_tag = entry.get("item")?;
            item_from_nbt(item_tag)
        })
        .filter(|stack| stack.count > 0 && stack.item.as_ref() != "minecraft:air")
        .collect()
}

fn extract_bundle_items(have: &Tag) -> Vec<ItemStack> {
    list_slice(have)
        .unwrap_or(&[])
        .iter()
        .filter_map(item_from_nbt)
        .filter(|stack| stack.count > 0 && stack.item.as_ref() != "minecraft:air")
        .collect()
}

/// `ItemPredicate.test(ItemInstance)` as encoded in NBT (`ContainerPredicate`, `BundlePredicate`).
fn matches_item_predicate_nbt(
    env: &PredicateEnv<'_>,
    pred: &Tag,
    stack: &ItemStack,
    depth: usize,
) -> bool {
    if depth > MAX_NESTING_DEPTH {
        return false;
    }
    let Tag::Compound(c) = pred else {
        return false;
    };
    if let Some(items_set) = c.get(&"items".into())
        && !holder_set_matches(env, "minecraft:item", items_set, &stack.item)
    {
        return false;
    }
    if let Some(count_bound) = c.get(&"count".into())
        && !matches_int_bounds(i64::from(stack.count), count_bound)
    {
        return false;
    }
    let need_components =
        c.get(&"components".into()).is_some() || c.get(&"predicates".into()).is_some();
    if !need_components {
        return true;
    }
    let components = effective_components(stack, env.items.component_defaults.get(&*stack.item));
    if let Some(exact) = c.get(&"components".into()) {
        let Tag::Compound(map) = exact else {
            return false;
        };
        for (k, want) in map {
            let id = canonical_id(&k.to_string_lossy());
            let Some(have) = effective_value(env, stack, &components, &id) else {
                return false;
            };
            if !exact_component_equals(env, &id, &have, want, depth + 1) {
                return false;
            }
        }
    }
    if let Some(partial) = c.get(&"predicates".into()) {
        let Tag::Compound(map) = partial else {
            return false;
        };
        for (k, sub_pred) in map {
            let id = canonical_id(&k.to_string_lossy());
            if !eval_sub_predicate(env, stack, &components, &id, sub_pred, depth + 1) {
                return false;
            }
        }
    }
    true
}

fn matches_firework_explosion_predicate(pred: &Tag, have: &Tag) -> bool {
    let (Tag::Compound(pc), Tag::Compound(hc)) = (pred, have) else {
        return false;
    };
    if let Some(shape) = pc.get(&"shape".into())
        && tag_str(shape) != hc.get(&"shape".into()).and_then(tag_str)
    {
        return false;
    }
    if let Some(twinkle) = pc.get(&"has_twinkle".into()) {
        let actual = hc
            .get(&"has_twinkle".into())
            .and_then(component_bool)
            .unwrap_or(false);
        if component_bool(twinkle) != Some(actual) {
            return false;
        }
    }
    if let Some(trail) = pc.get(&"has_trail".into()) {
        let actual = hc
            .get(&"has_trail".into())
            .and_then(component_bool)
            .unwrap_or(false);
        if component_bool(trail) != Some(actual) {
            return false;
        }
    }
    true
}

fn filterable_raw_str(tag: &Tag) -> Option<String> {
    match tag {
        Tag::String(s) => Some(s.to_string_lossy()),
        Tag::Compound(c) => c.get(&"raw".into()).and_then(tag_str),
        _ => None,
    }
}

fn filterable_raw_tag(tag: &Tag) -> Tag {
    match tag {
        Tag::Compound(c) => c.get(&"raw".into()).cloned().unwrap_or_else(|| tag.clone()),
        _ => tag.clone(),
    }
}

struct AttributeEntry {
    attribute: String,
    id: String,
    amount: f64,
    operation: String,
    slot: String,
}

fn extract_attribute_modifiers(have: &Tag) -> Vec<AttributeEntry> {
    let list = match have {
        Tag::Compound(c) => c.get(&"modifiers".into()).and_then(list_slice),
        _ => list_slice(have),
    };
    list.unwrap_or(&[])
        .iter()
        .filter_map(|entry| {
            let Tag::Compound(ec) = entry else {
                return None;
            };
            let attribute = canonical_id(&ec.get(&"type".into()).and_then(tag_str)?);
            let id = canonical_id(&ec.get(&"id".into()).and_then(tag_str)?);
            let amount = double_of(ec.get(&"amount".into())?)?;
            let operation = ec.get(&"operation".into()).and_then(tag_str)?;
            let slot = ec
                .get(&"slot".into())
                .and_then(tag_str)
                .unwrap_or_else(|| "any".to_owned());
            Some(AttributeEntry {
                attribute,
                id,
                amount,
                operation,
                slot,
            })
        })
        .collect()
}

fn matches_attribute_entry_predicate(
    env: &PredicateEnv<'_>,
    pred: &Tag,
    entry: &AttributeEntry,
) -> bool {
    let Tag::Compound(c) = pred else {
        return false;
    };
    if let Some(attr) = c.get(&"attribute".into())
        && !holder_set_matches(env, "minecraft:attribute", attr, &entry.attribute)
    {
        return false;
    }
    if let Some(id) = c.get(&"id".into())
        && tag_str(id).map(|s| canonical_id(&s)).as_deref() != Some(entry.id.as_str())
    {
        return false;
    }
    if let Some(amount) = c.get(&"amount".into())
        && !matches_double_bounds(entry.amount, amount)
    {
        return false;
    }
    if let Some(op) = c.get(&"operation".into())
        && tag_str(op).as_deref() != Some(entry.operation.as_str())
    {
        return false;
    }
    if let Some(slot) = c.get(&"slot".into())
        && tag_str(slot).as_deref() != Some(entry.slot.as_str())
    {
        return false;
    }
    true
}

// ---- Exact component equality (`=`, vanilla Objects.equals on decoded values) ----

fn exact_component_equals(
    env: &PredicateEnv<'_>,
    id: &str,
    have: &Tag,
    want: &Tag,
    depth: usize,
) -> bool {
    if depth > MAX_NESTING_DEPTH {
        return false;
    }
    match id {
        // Raw NBT components: `CustomData.equals` compares `CompoundTag.equals`.
        "minecraft:custom_data" | "minecraft:bucket_entity_data" => {
            let norm = |tag: &Tag| match tag {
                Tag::Compound(_) => Some(tag.clone()),
                Tag::String(s) => match parse_fully(&s.to_string_lossy()) {
                    Ok(c @ Tag::Compound(_)) => Some(c),
                    _ => None,
                },
                _ => None,
            };
            matches!((norm(have), norm(want)), (Some(a), Some(b)) if a == b)
        }
        "minecraft:entity_data" | "minecraft:block_entity_data" => {
            typed_entity_data_equal(have, want)
        }
        "minecraft:enchantments" | "minecraft:stored_enchantments" => {
            let norm = |tag: &Tag| -> Option<std::collections::BTreeMap<String, i32>> {
                let Tag::Compound(c) = tag else {
                    return None;
                };
                c.iter()
                    .map(|(k, v)| Some((canonical_id(&k.to_string_lossy()), int_of(v)? as i32)))
                    .collect()
            };
            matches!((norm(have), norm(want)), (Some(a), Some(b)) if a == b)
        }
        "minecraft:custom_name" | "minecraft:item_name" => text_component_equal(have, want),
        "minecraft:lore" => {
            let (Some(a), Some(b)) = (list_slice(have), list_slice(want)) else {
                return false;
            };
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|(x, y)| text_component_equal(x, y))
        }
        "minecraft:fireworks" => {
            matches!((norm_fireworks(have), norm_fireworks(want)), (Some(a), Some(b)) if a == b)
        }
        "minecraft:firework_explosion" => {
            matches!((norm_firework_explosion(have), norm_firework_explosion(want)), (Some(a), Some(b)) if a == b)
        }
        "minecraft:writable_book_content" => {
            matches!((norm_writable_book(have), norm_writable_book(want)), (Some(a), Some(b)) if a == b)
        }
        "minecraft:written_book_content" => written_book_equal(have, want),
        "minecraft:attribute_modifiers" => {
            matches!((norm_attribute_modifiers(have), norm_attribute_modifiers(want)), (Some(a), Some(b)) if a == b)
        }
        "minecraft:death_protection" => death_protection_equal(have, want),
        "minecraft:consumable" => consumable_equal(have, want),
        "minecraft:equippable" => equippable_equal(have, want),
        "minecraft:tool" => tool_equal(have, want),
        "minecraft:potion_contents" => potion_contents_equal(have, want),
        "minecraft:suspicious_stew_effects" => {
            matches!((norm_stew_effects(have), norm_stew_effects(want)), (Some(a), Some(b)) if a == b)
        }
        "minecraft:banner_patterns" => {
            matches!((norm_banner_patterns(have), norm_banner_patterns(want)), (Some(a), Some(b)) if a == b)
        }
        "minecraft:pot_decorations" => {
            matches!((norm_pot_decorations(have), norm_pot_decorations(want)), (Some(a), Some(b)) if a == b)
        }
        "minecraft:trim" => {
            let norm = |tag: &Tag| -> Option<(String, String)> {
                let Tag::Compound(c) = tag else {
                    return None;
                };
                Some((
                    canonical_id(&c.get(&"material".into()).and_then(tag_str)?),
                    canonical_id(&c.get(&"pattern".into()).and_then(tag_str)?),
                ))
            };
            matches!((norm(have), norm(want)), (Some(a), Some(b)) if a == b)
        }
        "minecraft:break_sound" | "minecraft:jukebox_playable" | "minecraft:instrument" => {
            matches!((tag_str(have), tag_str(want)), (Some(a), Some(b)) if canonical_id(&a) == canonical_id(&b))
        }
        "minecraft:map_color" => matches!((int_of(have), int_of(want)), (Some(a), Some(b)) if a == b),
        "minecraft:interact_animation" => {
            matches!((SwingAnimation::decode(have), SwingAnimation::decode(want)), (Some(a), Some(b)) if a == b)
        }
        "minecraft:repairable" => {
            let items_field = |tag: &Tag| match tag {
                Tag::Compound(c) => c.get(&"items".into()),
                _ => None,
            };
            matches!((items_field(have), items_field(want)), (Some(a), Some(b)) if holder_set_equal(a, b))
        }
        "minecraft:use_remainder" => item_template_equal(env, have, want, depth + 1),
        "minecraft:container" => container_equal(env, have, want, depth + 1),
        "minecraft:bundle_contents" | "minecraft:charged_projectiles" => {
            let (Some(a), Some(b)) = (list_slice(have), list_slice(want)) else {
                return false;
            };
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|(x, y)| item_template_equal(env, x, y, depth + 1))
        }
        "minecraft:bees" => bees_equal(have, want),
        _ => {
            // Shared decoded component codecs (covers all `DECODED_COMPONENTS`:
            // food, weapon, use_effects, use_cooldown, tooltip_display,
            // lodestone_tracker, container_loot, custom_model_data, damage,
            // max_damage, max_stack_size, repair_cost, dyed_color, etc.).
            if DECODED_COMPONENTS.contains(&id)
                && let (Ok(a), Ok(b)) = (
                    decoded_component_value(id, have, env.registries),
                    decoded_component_value(id, want, env.registries),
                )
            {
                if a == b {
                    return true;
                }
                let mk = |v: Tag| {
                    let mut c = Compound::new();
                    c.insert(JavaString::from(id), v);
                    let (damage, extra) = decode_components(Some(&Tag::Compound(c)));
                    ItemStack {
                        item: "minecraft:air".into(),
                        count: 1,
                        damage,
                        extra,
                    }
                };
                return component_equal(id, &mk(a), &mk(b));
            }
            (compare_nbt(want, Some(have)) && compare_nbt(have, Some(want)))
                || same_component_value(id, have, want)
        }
    }
}

fn text_component_equal(a: &Tag, b: &Tag) -> bool {
    let norm = |tag: &Tag| -> Tag {
        match tag {
            Tag::Compound(c) if c.len() == 1 => match c.get(&"text".into()) {
                Some(s @ Tag::String(_)) => s.clone(),
                _ => tag.clone(),
            },
            _ => tag.clone(),
        }
    };
    norm(a) == norm(b)
}

fn typed_entity_data_equal(a: &Tag, b: &Tag) -> bool {
    let (Tag::Compound(ca), Tag::Compound(cb)) = (a, b) else {
        return false;
    };
    let norm = |c: &Compound| {
        let mut out = c.clone();
        if let Some(id) = c.get(&"id".into()).and_then(tag_str) {
            out.insert("id".into(), Tag::String(canonical_id(&id).as_str().into()));
        }
        out
    };
    norm(ca) == norm(cb)
}

#[derive(PartialEq, Eq)]
struct NormExplosion {
    shape: String,
    colors: Vec<i32>,
    fade_colors: Vec<i32>,
    has_trail: bool,
    has_twinkle: bool,
}

fn int_list(tag: &Tag) -> Option<Vec<i32>> {
    Some(match tag {
        Tag::IntArray(v) => v.clone(),
        Tag::ByteArray(v) => v.iter().map(|&b| i32::from(b)).collect(),
        Tag::LongArray(v) => v.iter().map(|&l| l as i32).collect(),
        Tag::List(items) => items
            .iter()
            .map(|t| int_of(t).map(|n| n as i32))
            .collect::<Option<Vec<_>>>()?,
        _ => return None,
    })
}

fn norm_firework_explosion(tag: &Tag) -> Option<NormExplosion> {
    let Tag::Compound(c) = tag else {
        return None;
    };
    let shape = c.get(&"shape".into()).and_then(tag_str)?;
    let colors = match c.get(&"colors".into()) {
        Some(v) => int_list(v)?,
        None => Vec::new(),
    };
    let fade_colors = match c.get(&"fade_colors".into()) {
        Some(v) => int_list(v)?,
        None => Vec::new(),
    };
    let has_trail = match c.get(&"has_trail".into()) {
        Some(v) => component_bool(v)?,
        None => false,
    };
    let has_twinkle = match c.get(&"has_twinkle".into()) {
        Some(v) => component_bool(v)?,
        None => false,
    };
    Some(NormExplosion {
        shape,
        colors,
        fade_colors,
        has_trail,
        has_twinkle,
    })
}

fn norm_fireworks(tag: &Tag) -> Option<(u8, Vec<NormExplosion>)> {
    let Tag::Compound(c) = tag else {
        return None;
    };
    let flight = match c.get(&"flight_duration".into()) {
        Some(v) => {
            let n = int_of(v)?;
            u8::try_from(n).ok()?
        }
        None => 0,
    };
    let explosions = match c.get(&"explosions".into()) {
        Some(v) => list_slice(v)?
            .iter()
            .map(norm_firework_explosion)
            .collect::<Option<Vec<_>>>()?,
        None => Vec::new(),
    };
    Some((flight, explosions))
}

fn norm_filterable_str(tag: &Tag) -> Option<(String, Option<String>)> {
    match tag {
        Tag::String(s) => Some((s.to_string_lossy(), None)),
        Tag::Compound(c) => {
            let raw = c.get(&"raw".into()).and_then(tag_str)?;
            let filtered = c.get(&"filtered".into()).and_then(tag_str);
            Some((raw, filtered))
        }
        _ => None,
    }
}

fn norm_writable_book(tag: &Tag) -> Option<Vec<(String, Option<String>)>> {
    let Tag::Compound(c) = tag else {
        return None;
    };
    match c.get(&"pages".into()) {
        Some(v) => list_slice(v)?
            .iter()
            .map(norm_filterable_str)
            .collect::<Option<Vec<_>>>(),
        None => Some(Vec::new()),
    }
}

fn written_book_equal(a: &Tag, b: &Tag) -> bool {
    let (Tag::Compound(ca), Tag::Compound(cb)) = (a, b) else {
        return false;
    };
    let title_a = ca.get(&"title".into()).and_then(norm_filterable_str);
    let title_b = cb.get(&"title".into()).and_then(norm_filterable_str);
    if title_a.is_none() || title_a != title_b {
        return false;
    }
    let author_a = ca.get(&"author".into()).and_then(tag_str);
    let author_b = cb.get(&"author".into()).and_then(tag_str);
    if author_a.is_none() || author_a != author_b {
        return false;
    }
    let gen_a = ca.get(&"generation".into()).and_then(int_of).unwrap_or(0);
    let gen_b = cb.get(&"generation".into()).and_then(int_of).unwrap_or(0);
    if gen_a != gen_b {
        return false;
    }
    let res_a = ca
        .get(&"resolved".into())
        .and_then(component_bool)
        .unwrap_or(false);
    let res_b = cb
        .get(&"resolved".into())
        .and_then(component_bool)
        .unwrap_or(false);
    if res_a != res_b {
        return false;
    }
    let pages_a = ca.get(&"pages".into()).and_then(list_slice).unwrap_or(&[]);
    let pages_b = cb.get(&"pages".into()).and_then(list_slice).unwrap_or(&[]);
    if pages_a.len() != pages_b.len() {
        return false;
    }
    pages_a.iter().zip(pages_b).all(|(pa, pb)| {
        let split = |p: &Tag| -> (Tag, Option<Tag>) {
            match p {
                Tag::Compound(c) => match c.get(&"raw".into()) {
                    Some(raw) => (raw.clone(), c.get(&"filtered".into()).cloned()),
                    None => (p.clone(), None),
                },
                _ => (p.clone(), None),
            }
        };
        let (ra, fa) = split(pa);
        let (rb, fb) = split(pb);
        text_component_equal(&ra, &rb)
            && match (fa, fb) {
                (None, None) => true,
                (Some(x), Some(y)) => text_component_equal(&x, &y),
                _ => false,
            }
    })
}

#[derive(PartialEq, Eq)]
struct NormAttrEntry {
    attr: String,
    id: String,
    amount_bits: u64,
    operation: String,
    slot: String,
    display: Tag,
}

fn norm_attribute_modifiers(tag: &Tag) -> Option<Vec<NormAttrEntry>> {
    let entries = match tag {
        Tag::Compound(c) => list_slice(c.get(&"modifiers".into())?)?,
        _ => list_slice(tag)?,
    };
    entries
        .iter()
        .map(|entry| {
            let Tag::Compound(c) = entry else {
                return None;
            };
            let attr = canonical_id(&c.get(&"type".into()).and_then(tag_str)?);
            let id = canonical_id(&c.get(&"id".into()).and_then(tag_str)?);
            let amount_bits = f64_bits_key(double_of(c.get(&"amount".into())?)?);
            let operation = c.get(&"operation".into()).and_then(tag_str)?;
            let slot = c
                .get(&"slot".into())
                .and_then(tag_str)
                .unwrap_or_else(|| "any".to_owned());
            let display = c
                .get(&"display".into())
                .cloned()
                .unwrap_or_else(|| Tag::compound([("type", Tag::String("default".into()))]));
            Some(NormAttrEntry {
                attr,
                id,
                amount_bits,
                operation,
                slot,
                display,
            })
        })
        .collect()
}

fn death_protection_equal(a: &Tag, b: &Tag) -> bool {
    let (Tag::Compound(ca), Tag::Compound(cb)) = (a, b) else {
        return false;
    };
    let ea = ca
        .get(&"death_effects".into())
        .and_then(list_slice)
        .unwrap_or(&[]);
    let eb = cb
        .get(&"death_effects".into())
        .and_then(list_slice)
        .unwrap_or(&[]);
    ea == eb
}

fn consumable_equal(a: &Tag, b: &Tag) -> bool {
    let norm = |tag: &Tag| -> Option<(u32, String, String, bool, Vec<Tag>)> {
        let Tag::Compound(c) = tag else {
            return None;
        };
        let seconds = match c.get(&"consume_seconds".into()) {
            Some(v) => float_of(v)?,
            None => 1.6_f32,
        };
        let animation = c
            .get(&"animation".into())
            .and_then(tag_str)
            .unwrap_or_else(|| "eat".to_owned());
        let sound = c
            .get(&"sound".into())
            .and_then(tag_str)
            .map(|s| canonical_id(&s))
            .unwrap_or_else(|| "minecraft:entity.generic.eat".to_owned());
        let particles = match c.get(&"has_consume_particles".into()) {
            Some(v) => component_bool(v)?,
            None => true,
        };
        let effects = match c.get(&"on_consume_effects".into()) {
            Some(v) => list_slice(v)?.to_vec(),
            None => Vec::new(),
        };
        Some((f32_bits_key(seconds), animation, sound, particles, effects))
    };
    matches!((norm(a), norm(b)), (Some(x), Some(y)) if x == y)
}

fn equippable_equal(a: &Tag, b: &Tag) -> bool {
    let (Tag::Compound(ca), Tag::Compound(cb)) = (a, b) else {
        return false;
    };
    let slot_a = ca.get(&"slot".into()).and_then(tag_str);
    let slot_b = cb.get(&"slot".into()).and_then(tag_str);
    if slot_a.is_none() || slot_a != slot_b {
        return false;
    }
    let sound = |c: &Compound, key: &str, default: &str| {
        c.get(&JavaString::from(key))
            .and_then(tag_str)
            .map(|s| canonical_id(&s))
            .unwrap_or_else(|| default.to_owned())
    };
    if sound(ca, "equip_sound", "minecraft:item.armor.equip_generic")
        != sound(cb, "equip_sound", "minecraft:item.armor.equip_generic")
        || sound(ca, "shearing_sound", "minecraft:item.shears.snip")
            != sound(cb, "shearing_sound", "minecraft:item.shears.snip")
    {
        return false;
    }
    let opt_id = |c: &Compound, key: &str| {
        c.get(&JavaString::from(key))
            .and_then(tag_str)
            .map(|s| canonical_id(&s))
    };
    if opt_id(ca, "asset_id") != opt_id(cb, "asset_id")
        || opt_id(ca, "camera_overlay") != opt_id(cb, "camera_overlay")
    {
        return false;
    }
    match (
        ca.get(&"allowed_entities".into()),
        cb.get(&"allowed_entities".into()),
    ) {
        (None, None) => {}
        (Some(x), Some(y)) if holder_set_equal(x, y) => {}
        _ => return false,
    }
    for (key, default) in [
        ("dispensable", true),
        ("swappable", true),
        ("damage_on_hurt", true),
        ("equip_on_interact", false),
        ("can_be_sheared", false),
    ] {
        let ba = ca
            .get(&JavaString::from(key))
            .and_then(component_bool)
            .unwrap_or(default);
        let bb = cb
            .get(&JavaString::from(key))
            .and_then(component_bool)
            .unwrap_or(default);
        if ba != bb {
            return false;
        }
    }
    true
}

fn tool_equal(a: &Tag, b: &Tag) -> bool {
    let (Tag::Compound(ca), Tag::Compound(cb)) = (a, b) else {
        return false;
    };
    let speed = |c: &Compound| {
        c.get(&"default_mining_speed".into())
            .and_then(float_of)
            .unwrap_or(1.0)
    };
    let dpb = |c: &Compound| {
        c.get(&"damage_per_block".into())
            .and_then(int_of)
            .unwrap_or(1)
    };
    let creative = |c: &Compound| {
        c.get(&"can_destroy_blocks_in_creative".into())
            .and_then(component_bool)
            .unwrap_or(true)
    };
    if f32_bits_key(speed(ca)) != f32_bits_key(speed(cb))
        || dpb(ca) != dpb(cb)
        || creative(ca) != creative(cb)
    {
        return false;
    }
    let (Some(ra), Some(rb)) = (
        ca.get(&"rules".into()).and_then(list_slice),
        cb.get(&"rules".into()).and_then(list_slice),
    ) else {
        return false;
    };
    if ra.len() != rb.len() {
        return false;
    }
    ra.iter().zip(rb).all(|(x, y)| {
        let (Tag::Compound(cx), Tag::Compound(cy)) = (x, y) else {
            return false;
        };
        let blocks_ok = match (cx.get(&"blocks".into()), cy.get(&"blocks".into())) {
            (Some(bx), Some(by)) => holder_set_equal(bx, by),
            _ => false,
        };
        let speed_ok = cx
            .get(&"speed".into())
            .and_then(float_of)
            .map(f32_bits_key)
            == cy
                .get(&"speed".into())
                .and_then(float_of)
                .map(f32_bits_key);
        let drops_ok = cx.get(&"correct_for_drops".into()).and_then(component_bool)
            == cy.get(&"correct_for_drops".into()).and_then(component_bool);
        blocks_ok && speed_ok && drops_ok
    })
}

#[derive(PartialEq, Eq)]
struct NormMobEffect {
    id: String,
    amplifier: i8,
    duration: i32,
    ambient: bool,
    show_particles: bool,
    show_icon: bool,
    hidden_effect: Option<Box<NormMobEffect>>,
}

fn norm_mob_effect(tag: &Tag, depth: usize) -> Option<NormMobEffect> {
    if depth > MAX_NESTING_DEPTH {
        return None;
    }
    let Tag::Compound(c) = tag else {
        return None;
    };
    let hidden_effect = match c.get(&"hidden_effect".into()) {
        Some(h) => Some(Box::new(norm_mob_effect(h, depth + 1)?)),
        None => None,
    };
    Some(NormMobEffect {
        id: canonical_id(&c.get(&"id".into()).and_then(tag_str)?),
        amplifier: c.get(&"amplifier".into()).and_then(int_of).unwrap_or(0) as i8,
        duration: c.get(&"duration".into()).and_then(int_of).unwrap_or(0) as i32,
        ambient: c
            .get(&"ambient".into())
            .and_then(component_bool)
            .unwrap_or(false),
        show_particles: c
            .get(&"show_particles".into())
            .and_then(component_bool)
            .unwrap_or(true),
        show_icon: c
            .get(&"show_icon".into())
            .and_then(component_bool)
            .unwrap_or(true),
        hidden_effect,
    })
}

fn potion_contents_equal(a: &Tag, b: &Tag) -> bool {
    let norm = |tag: &Tag| -> Option<(
        Option<String>,
        Option<i32>,
        Vec<NormMobEffect>,
        Option<String>,
    )> {
        match tag {
            Tag::String(s) => Some((
                Some(canonical_id(&s.to_string_lossy())),
                None,
                Vec::new(),
                None,
            )),
            Tag::Compound(c) => {
                let potion = c
                    .get(&"potion".into())
                    .and_then(tag_str)
                    .map(|s| canonical_id(&s));
                let color = c
                    .get(&"custom_color".into())
                    .and_then(int_of)
                    .map(|n| n as i32);
                let effects = match c.get(&"custom_effects".into()) {
                    Some(v) => list_slice(v)?
                        .iter()
                        .map(|e| norm_mob_effect(e, 0))
                        .collect::<Option<Vec<_>>>()?,
                    None => Vec::new(),
                };
                let name = c.get(&"custom_name".into()).and_then(tag_str);
                Some((potion, color, effects, name))
            }
            _ => None,
        }
    };
    matches!((norm(a), norm(b)), (Some(x), Some(y)) if x == y)
}

fn norm_stew_effects(tag: &Tag) -> Option<Vec<(String, i32)>> {
    list_slice(tag)?
        .iter()
        .map(|entry| {
            let Tag::Compound(c) = entry else {
                return None;
            };
            let id = canonical_id(&c.get(&"id".into()).and_then(tag_str)?);
            let dur = c.get(&"duration".into()).and_then(int_of).unwrap_or(160) as i32;
            Some((id, dur))
        })
        .collect()
}

fn norm_banner_patterns(tag: &Tag) -> Option<Vec<(String, String)>> {
    list_slice(tag)?
        .iter()
        .map(|entry| {
            let Tag::Compound(c) = entry else {
                return None;
            };
            let pattern = canonical_id(&c.get(&"pattern".into()).and_then(tag_str)?);
            let color = c.get(&"color".into()).and_then(tag_str)?;
            Some((pattern, color))
        })
        .collect()
}

fn norm_pot_decorations(tag: &Tag) -> Option<[String; 4]> {
    let brick = || "minecraft:brick".to_owned();
    match tag {
        Tag::List(items) => {
            let get = |i: usize| {
                items
                    .get(i)
                    .and_then(tag_str)
                    .map(|s| canonical_id(&s))
                    .unwrap_or_else(brick)
            };
            Some([get(0), get(1), get(2), get(3)])
        }
        Tag::Compound(c) => {
            let get = |k: &str| {
                c.get(&JavaString::from(k))
                    .and_then(tag_str)
                    .map(|s| canonical_id(&s))
                    .unwrap_or_else(brick)
            };
            Some([get("back"), get("left"), get("right"), get("front")])
        }
        _ => None,
    }
}

fn holder_set_equal(a: &Tag, b: &Tag) -> bool {
    let norm = |tag: &Tag| -> Option<Vec<String>> {
        match tag {
            Tag::String(s) => {
                let raw = s.to_string_lossy();
                if let Some(t) = raw.strip_prefix('#') {
                    Some(vec![format!("#{}", canonical_id(t))])
                } else {
                    Some(vec![canonical_id(&raw)])
                }
            }
            _ => list_slice(tag)?
                .iter()
                .map(|t| tag_str(t).map(|s| canonical_id(&s)))
                .collect::<Option<Vec<_>>>(),
        }
    };
    matches!((norm(a), norm(b)), (Some(x), Some(y)) if x == y)
}

fn item_template_equal(env: &PredicateEnv<'_>, a: &Tag, b: &Tag, depth: usize) -> bool {
    let (Tag::Compound(ca), Tag::Compound(cb)) = (a, b) else {
        return false;
    };
    let (Some(id_a), Some(id_b)) = (
        ca.get(&"id".into())
            .and_then(tag_str)
            .map(|s| canonical_id(&s)),
        cb.get(&"id".into())
            .and_then(tag_str)
            .map(|s| canonical_id(&s)),
    ) else {
        return false;
    };
    if id_a != id_b {
        return false;
    }
    let count_a = ca.get(&"count".into()).and_then(int_of).unwrap_or(1);
    let count_b = cb.get(&"count".into()).and_then(int_of).unwrap_or(1);
    if count_a != count_b {
        return false;
    }
    let proto = env.items.component_defaults.get(&id_a);
    let build_eff = |c: &Compound| -> Compound {
        let mut eff = proto.cloned().unwrap_or_default();
        if let Some(Tag::Compound(patch)) = c.get(&"components".into()) {
            for (k, v) in patch {
                let ks = k.to_string_lossy();
                if let Some(rem) = ks.strip_prefix('!') {
                    eff.remove(&JavaString::from(canonical_id(rem).as_str()));
                } else {
                    eff.insert(JavaString::from(canonical_id(&ks).as_str()), v.clone());
                }
            }
        }
        eff
    };
    let eff_a = build_eff(ca);
    let eff_b = build_eff(cb);
    if eff_a.len() != eff_b.len() {
        return false;
    }
    eff_a.iter().all(|(k, va)| {
        let ks = k.to_string_lossy();
        eff_b
            .get(k)
            .is_some_and(|vb| exact_component_equals(env, &ks, va, vb, depth + 1))
    })
}

fn container_equal(env: &PredicateEnv<'_>, a: &Tag, b: &Tag, depth: usize) -> bool {
    let (Some(la), Some(lb)) = (list_slice(a), list_slice(b)) else {
        return false;
    };
    let extract = |list: &[Tag]| -> Option<std::collections::BTreeMap<i64, &Tag>> {
        let mut map = std::collections::BTreeMap::new();
        for entry in list {
            let Tag::Compound(c) = entry else {
                return None;
            };
            let slot = int_of(c.get(&"slot".into())?)?;
            let item = c.get(&"item".into())?;
            map.insert(slot, item);
        }
        Some(map)
    };
    let (Some(ma), Some(mb)) = (extract(la), extract(lb)) else {
        return false;
    };
    ma.len() == mb.len()
        && ma.iter().all(|(slot, ia)| {
            mb.get(slot)
                .is_some_and(|ib| item_template_equal(env, ia, ib, depth + 1))
        })
}

fn bees_equal(a: &Tag, b: &Tag) -> bool {
    let (Some(la), Some(lb)) = (list_slice(a), list_slice(b)) else {
        return false;
    };
    if la.len() != lb.len() {
        return false;
    }
    la.iter().zip(lb).all(|(x, y)| {
        let (Tag::Compound(cx), Tag::Compound(cy)) = (x, y) else {
            return false;
        };
        let entity_ok = match (cx.get(&"entity_data".into()), cy.get(&"entity_data".into())) {
            (Some(ex), Some(ey)) => typed_entity_data_equal(ex, ey),
            _ => false,
        };
        let ticks_ok = cx.get(&"ticks_in_hive".into()).and_then(int_of)
            == cy.get(&"ticks_in_hive".into()).and_then(int_of);
        let min_ok = cx.get(&"min_ticks_in_hive".into()).and_then(int_of)
            == cy.get(&"min_ticks_in_hive".into()).and_then(int_of);
        entity_ok && ticks_ok && min_ok
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Arc;

    fn snbt(s: &str) -> Tag {
        parse_fully(s).unwrap_or_else(|e| panic!("bad snbt {s}: {}", e.message.plain()))
    }

    fn compound(s: &str) -> Compound {
        match snbt(s) {
            Tag::Compound(c) => c,
            other => panic!("expected compound: {other:?}"),
        }
    }

    fn test_items() -> Items {
        let common = r#"{
            "minecraft:max_stack_size": 64,
            "minecraft:lore": [],
            "minecraft:enchantments": {},
            "minecraft:repair_cost": 0,
            "minecraft:attribute_modifiers": [],
            "minecraft:rarity": "common",
            "minecraft:tooltip_display": {},
            "minecraft:use_effects": {}
        }"#;
        let with_extra = |extra: &str| {
            let mut base = compound(common);
            for (k, v) in compound(extra) {
                base.insert(k, v);
            }
            base
        };
        let mut defaults: HashMap<String, Compound> = HashMap::new();
        defaults.insert("minecraft:stone".into(), compound(common));
        defaults.insert(
            "minecraft:firework_rocket".into(),
            with_extra(r#"{"minecraft:fireworks": {flight_duration: 1b}}"#),
        );
        defaults.insert(
            "minecraft:diamond_sword".into(),
            with_extra(
                r#"{
                    "minecraft:max_stack_size": 1,
                    "minecraft:damage": 0,
                    "minecraft:max_damage": 1561,
                    "minecraft:attribute_modifiers": [
                        {type: "minecraft:attack_damage", id: "minecraft:base_attack_damage", amount: 6.0d, operation: "add_value", slot: "mainhand"}
                    ]
                }"#,
            ),
        );
        defaults.insert(
            "minecraft:shulker_box".into(),
            with_extra(r#"{"minecraft:max_stack_size": 1, "minecraft:container": []}"#),
        );
        defaults.insert(
            "minecraft:bundle".into(),
            with_extra(r#"{"minecraft:max_stack_size": 1, "minecraft:bundle_contents": []}"#),
        );
        defaults.insert(
            "minecraft:writable_book".into(),
            with_extra(
                r#"{"minecraft:max_stack_size": 1, "minecraft:writable_book_content": {}}"#,
            ),
        );
        defaults.insert(
            "minecraft:enchanted_book".into(),
            with_extra(
                r#"{"minecraft:max_stack_size": 1, "minecraft:stored_enchantments": {}}"#,
            ),
        );
        defaults.insert(
            "minecraft:music_disc_cat".into(),
            with_extra(r#"{"minecraft:max_stack_size": 1, "minecraft:jukebox_playable": "minecraft:cat"}"#),
        );
        defaults.insert(
            "minecraft:potion".into(),
            with_extra(r#"{"minecraft:max_stack_size": 1, "minecraft:potion_contents": {}}"#),
        );
        let mut items = Items::empty();
        items.component_defaults = Arc::new(defaults);
        items
    }

    fn stack_with(item: &str, count: u32, patch_snbt: Option<&str>) -> ItemStack {
        let (damage, extra) = match patch_snbt {
            Some(p) => {
                let tag = snbt(p);
                horizon_items::item_data::decode_components_for_item(item, Some(&tag))
            }
            None => (0, None),
        };
        ItemStack {
            item: Arc::from(item),
            count,
            damage,
            extra,
        }
    }

    fn pred(components: &str) -> ItemInput {
        ItemInput {
            id: "*".into(),
            tag: false,
            any: true,
            components: Some(components.into()),
        }
    }

    #[test]
    fn sub_predicates_on_plain_and_patched_stacks_match_vanilla_26_3() {
        let items = test_items();
        let registries = Registries::default();
        let no_tags = |_: &str, _: &str| Vec::new();
        let env = PredicateEnv {
            items: &items,
            registries: &registries,
            tag_lookup: &no_tags,
        };

        // 1. custom_data~{}: CustomDataPredicate defaults absent component to CustomData.EMPTY.
        let plain_stone = stack_with("minecraft:stone", 1, None);
        assert!(stack_matches_in(&env, &pred("[minecraft:custom_data~{}]"), &plain_stone));
        assert!(stack_matches_in(&env, &pred(r#"[minecraft:custom_data~"{}"]"#), &plain_stone));
        assert!(!stack_matches_in(&env, &pred("[minecraft:custom_data~{a:1b}]"), &plain_stone));
        let tagged_stone = stack_with(
            "minecraft:stone",
            1,
            Some(r#"{"minecraft:custom_data":{a:1b,b:2}}"#),
        );
        assert!(stack_matches_in(&env, &pred("[minecraft:custom_data~{a:1b}]"), &tagged_stone));
        assert!(!stack_matches_in(&env, &pred("[minecraft:custom_data~{a:1}]"), &tagged_stone));

        // 2. enchantments~[] and stored_enchantments~[]: plain stack has prototype enchantments={}.
        assert!(stack_matches_in(&env, &pred("[minecraft:enchantments~[]]"), &plain_stone));
        assert!(!stack_matches_in(&env, &pred("[minecraft:stored_enchantments~[]]"), &plain_stone));
        let plain_ench_book = stack_with("minecraft:enchanted_book", 1, None);
        assert!(stack_matches_in(&env, &pred("[minecraft:stored_enchantments~[]]"), &plain_ench_book));
        let no_ench_stone = stack_with(
            "minecraft:stone",
            1,
            Some(r#"{"!minecraft:enchantments":{}}"#),
        );
        assert!(!stack_matches_in(&env, &pred("[minecraft:enchantments~[]]"), &no_ench_stone));
        let sharp_sword = stack_with(
            "minecraft:diamond_sword",
            1,
            Some(r#"{"minecraft:enchantments":{"minecraft:sharpness":3}}"#),
        );
        assert!(stack_matches_in(
            &env,
            &pred(r#"[minecraft:enchantments~[{enchantments:"minecraft:sharpness",levels:{min:2}}]]"#),
            &sharp_sword
        ));
        assert!(!stack_matches_in(
            &env,
            &pred(r#"[minecraft:enchantments~[{enchantments:"minecraft:sharpness",levels:{min:4}}]]"#),
            &sharp_sword
        ));
        assert!(stack_matches_in(&env, &pred("[minecraft:enchantments~[{}]]"), &sharp_sword));
        assert!(!stack_matches_in(&env, &pred("[minecraft:enchantments~[{}]]"), &plain_stone));

        // 3. damage~: both damage and durability bounds, respecting prototype and !damage removal.
        let plain_sword = stack_with("minecraft:diamond_sword", 1, None);
        assert!(stack_matches_in(&env, &pred("[minecraft:damage~{damage:0}]"), &plain_sword));
        assert!(stack_matches_in(&env, &pred("[minecraft:damage~{durability:1561}]"), &plain_sword));
        assert!(stack_matches_in(&env, &pred("[minecraft:damage~{durability:{min:1000}}]"), &plain_sword));
        assert!(!stack_matches_in(&env, &pred("[minecraft:damage~{damage:0}]"), &plain_stone));
        let worn_sword = stack_with(
            "minecraft:diamond_sword",
            1,
            Some(r#"{"minecraft:damage":100,"minecraft:max_damage":250}"#),
        );
        assert!(stack_matches_in(
            &env,
            &pred("[minecraft:damage~{damage:100,durability:150}]"),
            &worn_sword
        ));
        let no_dmg_sword = stack_with(
            "minecraft:diamond_sword",
            1,
            Some(r#"{"!minecraft:damage":{}}"#),
        );
        assert!(!stack_matches_in(&env, &pred("[minecraft:damage~{}]"), &no_dmg_sword));

        // 4. fireworks~ and firework_explosion~: prototype rocket has flight_duration=1, explosions=[].
        let plain_rocket = stack_with("minecraft:firework_rocket", 1, None);
        assert!(stack_matches_in(&env, &pred("[minecraft:fireworks~{flight_duration:1}]"), &plain_rocket));
        assert!(stack_matches_in(&env, &pred("[minecraft:fireworks~{explosions:{size:0}}]"), &plain_rocket));
        assert!(!stack_matches_in(&env, &pred("[minecraft:fireworks~{flight_duration:2}]"), &plain_rocket));
        let star_rocket = stack_with(
            "minecraft:firework_rocket",
            1,
            Some(r#"{"minecraft:fireworks":{flight_duration:2b,explosions:[{shape:"star",has_twinkle:1b}]}}"#),
        );
        assert!(stack_matches_in(
            &env,
            &pred(r#"[minecraft:fireworks~{flight_duration:2,explosions:{contains:[{shape:"star",has_twinkle:true,has_trail:false}]}}]"#),
            &star_rocket
        ));
        let star = stack_with(
            "minecraft:firework_star",
            1,
            Some(r#"{"minecraft:firework_explosion":{shape:"creeper",has_trail:1b}}"#),
        );
        assert!(stack_matches_in(
            &env,
            &pred(r#"[minecraft:firework_explosion~{shape:"creeper",has_trail:true,has_twinkle:false}]"#),
            &star
        ));

        // 5. container~ and bundle_contents~: empty prototypes & nested ItemPredicates.
        let plain_shulker = stack_with("minecraft:shulker_box", 1, None);
        assert!(stack_matches_in(&env, &pred("[minecraft:container~{items:{size:0}}]"), &plain_shulker));
        assert!(!stack_matches_in(&env, &pred("[minecraft:container~{items:{size:{min:1}}}]"), &plain_shulker));
        assert!(!stack_matches_in(&env, &pred("[minecraft:container~{items:{size:0}}]"), &plain_stone));
        let filled_shulker = stack_with(
            "minecraft:shulker_box",
            1,
            Some(r#"{"minecraft:container":[{slot:0,item:{id:"minecraft:stone",count:3}}]}"#),
        );
        assert!(stack_matches_in(
            &env,
            &pred(r#"[minecraft:container~{items:{size:1,contains:[{items:"minecraft:stone",count:3}]}}]"#),
            &filled_shulker
        ));
        let filled_bundle = stack_with(
            "minecraft:bundle",
            1,
            Some(r#"{"minecraft:bundle_contents":[{id:"minecraft:stone",count:2}]}"#),
        );
        assert!(stack_matches_in(
            &env,
            &pred(r#"[minecraft:bundle_contents~{items:{count:[{test:{items:"minecraft:stone"},count:1}]}}]"#),
            &filled_bundle
        ));

        // 6. attribute_modifiers~: plain stacks have prototype []; diamond_sword has attack_damage.
        assert!(stack_matches_in(&env, &pred("[minecraft:attribute_modifiers~{modifiers:{size:0}}]"), &plain_stone));
        assert!(stack_matches_in(
            &env,
            &pred(r#"[minecraft:attribute_modifiers~{modifiers:{size:{min:1},contains:[{attribute:"minecraft:attack_damage",amount:6.0d,operation:"add_value",slot:"mainhand"}]}}]"#),
            &plain_sword
        ));

        // 7. writable_book_content~ and written_book_content~.
        let plain_book = stack_with("minecraft:writable_book", 1, None);
        assert!(stack_matches_in(&env, &pred("[minecraft:writable_book_content~{pages:{size:0}}]"), &plain_book));
        let draft_book = stack_with(
            "minecraft:writable_book",
            1,
            Some(r#"{"minecraft:writable_book_content":{pages:["hello"]}}"#),
        );
        assert!(stack_matches_in(
            &env,
            &pred(r#"[minecraft:writable_book_content~{pages:{contains:["hello"]}}]"#),
            &draft_book
        ));
        let written = stack_with(
            "minecraft:written_book",
            1,
            Some(r#"{"minecraft:written_book_content":{title:"Tales",author:"Alex",pages:["Page 1"]}}"#),
        );
        assert!(stack_matches_in(
            &env,
            &pred(r#"[minecraft:written_book_content~{author:"Alex",title:"Tales",generation:0,resolved:false,pages:{contains:["Page 1"]}}]"#),
            &written
        ));

        // 8. potion_contents~ (26.3 `{potions, effects}`), trim~, jukebox_playable~, villager/variant~.
        let swift_potion = stack_with(
            "minecraft:potion",
            1,
            Some(r#"{"minecraft:potion_contents":{potion:"minecraft:swiftness"}}"#),
        );
        assert!(stack_matches_in(
            &env,
            &pred(r#"[minecraft:potion_contents~{potions:"minecraft:swiftness",effects:{contains:[{"minecraft:speed":{amplifier:0}}]}}]"#),
            &swift_potion
        ));
        let trimmed = stack_with(
            "minecraft:diamond_sword",
            1,
            Some(r#"{"minecraft:trim":{material:"minecraft:iron",pattern:"minecraft:coast"}}"#),
        );
        assert!(stack_matches_in(
            &env,
            &pred(r#"[minecraft:trim~{material:"minecraft:iron",pattern:"minecraft:coast"}]"#),
            &trimmed
        ));
        let disc = stack_with("minecraft:music_disc_cat", 1, None);
        assert!(stack_matches_in(&env, &pred(r#"[minecraft:jukebox_playable~{song:"minecraft:cat"}]"#), &disc));
        let egg = stack_with(
            "minecraft:stone",
            1,
            Some(r#"{"minecraft:villager/variant":"minecraft:plains"}"#),
        );
        assert!(stack_matches_in(&env, &pred(r#"[minecraft:villager/variant~"minecraft:plains"]"#), &egg));

        // 9. Existence predicates (`comp~{}`) and `count` pseudo-component presence.
        assert!(stack_matches_in(&env, &pred("[minecraft:max_stack_size~{}]"), &plain_stone));
        assert!(stack_matches_in(&env, &pred("[count]"), &plain_stone));
        assert!(!stack_matches_in(&env, &pred("[!count]"), &plain_stone));
        assert!(stack_matches_in(&env, &pred("[count=1b]"), &plain_stone));
        let removed_use_effects = stack_with(
            "minecraft:stone",
            1,
            Some(r#"{"!minecraft:use_effects":{}}"#),
        );
        assert!(stack_matches_in(&env, &pred("[!minecraft:use_effects]"), &removed_use_effects));
        assert!(!stack_matches_in(&env, &pred("[minecraft:use_effects~{}]"), &removed_use_effects));
    }

    #[test]
    fn exact_component_predicates_compare_decoded_effective_values() {
        let items = test_items();
        let registries = Registries::default();
        let no_tags = |_: &str, _: &str| Vec::new();
        let env = PredicateEnv {
            items: &items,
            registries: &registries,
            tag_lookup: &no_tags,
        };

        // Plain firework rocket vs explicit default explosions & Int flight_duration.
        let plain_rocket = stack_with("minecraft:firework_rocket", 1, None);
        assert!(stack_matches_in(
            &env,
            &pred("[minecraft:fireworks={flight_duration:1,explosions:[]}]"),
            &plain_rocket
        ));
        assert!(stack_matches_in(
            &env,
            &pred("[minecraft:fireworks={flight_duration:1b}]"),
            &plain_rocket
        ));
        assert!(!stack_matches_in(
            &env,
            &pred("[minecraft:fireworks={flight_duration:2,explosions:[]}]"),
            &plain_rocket
        ));

        // Plain writable_book prototype `{}` equals `{pages:[]}`.
        let plain_book = stack_with("minecraft:writable_book", 1, None);
        assert!(stack_matches_in(
            &env,
            &pred("[minecraft:writable_book_content={pages:[]}]"),
            &plain_book
        ));

        // Attribute modifiers: Int amount vs Double amount and omitted slot vs slot:"any".
        let armor_item = stack_with(
            "minecraft:stone",
            1,
            Some(r#"{"minecraft:attribute_modifiers":[{type:"minecraft:armor",amount:1.0d,id:"minecraft:fz",operation:"add_value"}]}"#),
        );
        assert!(stack_matches_in(
            &env,
            &pred(r#"[minecraft:attribute_modifiers=[{type:"armor",amount:1,id:"fz",operation:"add_value",slot:"any"}]]"#),
            &armor_item
        ));

        // Death protection `{}` equals `{death_effects:[]}`.
        let dp = stack_with("minecraft:stone", 1, Some(r#"{"minecraft:death_protection":{}}"#));
        assert!(stack_matches_in(
            &env,
            &pred("[minecraft:death_protection={death_effects:[]}]"),
            &dp
        ));

        // Food, consumable, potion_contents, suspicious_stew_effects defaults.
        let food = stack_with(
            "minecraft:stone",
            1,
            Some(r#"{"minecraft:food":{nutrition:2,saturation:0.5f}}"#),
        );
        assert!(stack_matches_in(
            &env,
            &pred("[minecraft:food={nutrition:2,saturation:0.5d,can_always_eat:false}]"),
            &food
        ));
        let potion = stack_with(
            "minecraft:potion",
            1,
            Some(r#"{"minecraft:potion_contents":"minecraft:swiftness"}"#),
        );
        assert!(stack_matches_in(
            &env,
            &pred(r#"[minecraft:potion_contents={potion:"swiftness",custom_effects:[]}]"#),
            &potion
        ));

        // Raw custom_data stays tag-type strict (`1b != 1`).
        let custom = stack_with("minecraft:stone", 1, Some(r#"{"minecraft:custom_data":{a:1b}}"#));
        assert!(stack_matches_in(&env, &pred("[minecraft:custom_data={a:1b}]"), &custom));
        assert!(!stack_matches_in(&env, &pred("[minecraft:custom_data={a:1}]"), &custom));
    }
}
