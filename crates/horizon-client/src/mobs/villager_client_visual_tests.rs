use super::*;

#[test]
fn profession_cache_names_remain_borrowed_after_interner_limit() {
    for index in 0..4096 {
        interned(format_args!("test/interner/{index}"));
    }
    assert!(matches!(
        profession_texture("entity/villager", "test:beyond_limit"),
        Cow::Borrowed("test:entity/villager/profession/beyond_limit")
    ));
    assert!(
        texture(
            &ProfessionState::Unresolved("missing:retired".into()),
            false
        )
        .is_none()
    );
    assert!(texture(&ProfessionState::None, false).is_none());
}
