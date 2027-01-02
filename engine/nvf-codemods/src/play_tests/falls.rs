#[test]
fn fall_damage_uses_the_code_mod_hook_after_landing_rules() {
    use crate::codemods::m3b_tests::{load_hooks, sim};
    nvf_play::falls::codemod_test_support::check_falls(sim(), load_hooks);
}
