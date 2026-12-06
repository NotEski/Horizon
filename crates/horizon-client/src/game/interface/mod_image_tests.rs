//! A client mod's own image (`ClientHost::mod_image`): its atlas slot follows the loaded mods,
//! native or wasm, with no mixin (arismoko/horizon#4437).
use super::resource_tables::mod_image_slot;
use mod_api::{Hooks, ModEntry};
use mod_platform::testing::with_mods;

/// A mod with no hook and no mixin: it only uses the API.
struct ApiOnly;

#[mod_api::__subscriptions]
impl Hooks for ApiOnly {}

#[test]
fn the_slot_follows_the_loaded_client_mods_native_or_wasm() {
    assert!(!with_mods(Vec::new().into(), mod_image_slot), "no mod");
    let native = vec![ModEntry::new("api-only", Box::new(ApiOnly))];
    assert!(
        with_mods(native.into(), mod_image_slot),
        "a native mod with no mixin"
    );
    let wasm = vec![ModEntry::wasm("wasm-mod", Box::new(ApiOnly))];
    assert!(with_mods(wasm.into(), mod_image_slot), "a wasm mod");
}

