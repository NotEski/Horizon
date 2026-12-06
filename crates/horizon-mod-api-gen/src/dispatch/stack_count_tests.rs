use super::*;

#[test]
fn count_policy_applies_only_to_the_named_output() {
    let stacks: Type = syn::parse_quote!(&mut Vec<ItemStack>);
    let output = ("drops".into(), &stacks);
    let crossing = stack_crossing_routed(
        &[("extra".into(), &stacks)],
        Some(&output),
        true,
        "AnyCollector",
        false,
        None,
        &Default::default(),
        Some("drops"),
    )
    .unwrap();
    let (extra, drops) = crossing
        .before
        .split_once("let mut __accepted_drops")
        .unwrap();
    assert!(extra.contains("value.try_into_engine(&**items)?"));
    assert!(!extra.contains("value.try_into_engine_preserving_count"));
    assert!(drops.contains("value.try_into_engine_preserving_count(&**items)?"));
}

#[test]
fn declared_stack_collectors_use_the_same_count_conversion() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let hook = Hook {
        name: "any_collector".into(),
        contract: Contract::Collect,
        out: Some("drops".into()),
        call: vec![("drops".into(), "&mut Vec<ItemStack>".into())],
        stack_count: Some(crate::catalog::StackCount::Trim),
        ..Hook::sample(
            "horizon_client::game::native_hooks::any::Game<'_>::native_any_collector",
            Side::Server,
        )
    };
    let method: syn::ItemFn = syn::parse_quote! {
        fn native_any_collector(&mut self, call: AnyCollectorCall<'_>) { let _ = (call,); }
    };
    let sources = emit(&root, std::iter::once(&hook), &[method], &[]).unwrap();
    assert!(sources.fire.contains("try_into_engine_preserving_count"));
    assert!(
        sources
            .fire
            .contains("let AnyCollectorCall { drops } = call;")
    );
    syn::parse_file(&sources.fire).unwrap();
}
