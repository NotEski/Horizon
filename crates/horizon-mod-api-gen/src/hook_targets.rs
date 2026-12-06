//! Native hook targets come from definitions, not declaration file names.
use crate::catalog::Catalog;
use quote::ToTokens;
use std::{collections::BTreeMap, fs, path::Path};

fn definitions(root: &Path) -> Result<BTreeMap<String, (String, syn::Signature)>, String> {
    let mut targets = BTreeMap::new();
    for path in horizon_game_discovery::native_hook_files(root)? {
        let area = path.file_stem().unwrap().to_str().unwrap();
        let file = syn::parse_file(&fs::read_to_string(&path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        for item in file.items {
            let syn::Item::Impl(item) = item else {
                continue;
            };
            if item.trait_.is_some() {
                continue;
            }
            let ty = item.self_ty.to_token_stream().to_string().replace(' ', "");

            for member in item.items {
                let syn::ImplItem::Fn(method) = member else {
                    continue;
                };
                let name = method.sig.ident.to_string();
                if !name.starts_with("native_") {
                    continue;
                }
                let target = format!("horizon_client::game::native_hooks::{area}::{ty}::{name}");
                if targets
                    .insert(format!("{ty}::{name}"), (target, method.sig))
                    .is_some()
                {
                    return Err(format!("duplicate native hook definition: {name}"));
                }
            }
        }
    }
    Ok(targets)
}

pub(crate) fn resolve(root: &Path, catalog: &mut Catalog) -> Result<(), String> {
    let targets = definitions(root)?;
    for hook in &mut catalog.hooks {
        if hook
            .target
            .starts_with("horizon_client::game::native_hooks::")
        {
            let tail = hook
                .target
                .strip_prefix("horizon_client::game::native_hooks::")
                .unwrap();
            let name = tail.split("::").skip(1).collect::<Vec<_>>().join("::");
            let (target, signature) = targets
                .get(&name)
                .ok_or_else(|| format!("{}: no native definition", hook.name))?;
            if hook.stack_count.is_some() && hook.call.is_empty() {
                let output = signature.inputs.iter().find_map(|input| {
                    let syn::FnArg::Typed(input) = input else {
                        return None;
                    };
                    let syn::Pat::Ident(parameter) = &*input.pat else {
                        return None;
                    };
                    (Some(parameter.ident.to_string()).as_ref() == hook.out.as_ref())
                        .then_some(&*input.ty)
                });
                crate::catalog::validate_stack_count_output(&hook.name, output)
                    .map_err(|e| e.to_string())?;
            }
            hook.target = target.clone();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {}

#[cfg(test)]
#[test]
fn stack_count_rejects_inferred_non_stack_outputs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut catalog = Catalog::load(&root).unwrap();
    let hook = catalog
        .hooks
        .iter_mut()
        .find(|h| h.name == "can_equip")
        .unwrap();
    hook.stack_count = Some(crate::catalog::StackCount::Trim);
    assert!(
        resolve(&root, &mut catalog)
            .unwrap_err()
            .contains("mutable Vec<ItemStack>")
    );
}
