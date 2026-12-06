use mod_api::MathProfile;

fn assert_platform_profile(actual: MathProfile) {
    // Independent literal expectations, including Windows ARM's precedence.
    #[cfg(target_arch = "aarch64")]
    assert_eq!(actual, MathProfile::Aarch64Fma);
    #[cfg(all(windows, not(target_arch = "aarch64")))]
    assert_eq!(actual, MathProfile::CorrectlyRounded);
    #[cfg(all(not(windows), not(target_arch = "aarch64")))]
    assert_eq!(actual, MathProfile::LibmRounding);
}

#[test]
fn math_profile_selection_matches_platform_and_is_stable() {
    let first = super::selected_profile();
    assert_platform_profile(first);
    for _ in 0..128 {
        assert_eq!(super::selected_profile(), first);
    }
}

