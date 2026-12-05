//! Verify that dithered depth-only prepass shaders (`!MAY_DISCARD` + `VISIBILITY_RANGE_DITHER`)
//! compose through WESL and validate in Naga with zero `@group(3)` material bindings, while
//! alpha-discarding variants (`MAY_DISCARD`) continue to compose cleanly.

mod support;
use support::Compiler;

fn group_bindings(compiled: &support::Compiled, group: u32) -> Vec<(u32, Option<String>)> {
    compiled
        .module
        .global_variables
        .iter()
        .filter_map(|(_, var)| match var.binding {
            Some(binding) if binding.group == group => Some((binding.binding, var.name.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn dithered_opaque_prepass_shaders_have_zero_material_group_bindings() {
    let mut compiler = Compiler::with_ambient_occlusion_hook();
    for shader in [
        "nvf_assets/nif_prepass.wesl",
        "nvf_assets/fade_prepass.wesl",
    ] {
        for extra in [
            &["PREPASS_PIPELINE", "DEPTH_PREPASS", "VISIBILITY_RANGE_DITHER"][..],
            &[
                "PREPASS_PIPELINE",
                "DEPTH_PREPASS",
                "VISIBILITY_RANGE_DITHER",
                "BINDLESS",
            ][..],
        ] {
            let compiled = compiler.compile(shader, extra);
            let group3 = group_bindings(&compiled, 3);
            assert!(
                group3.is_empty(),
                "{shader} with {extra:?} must not bind @group(3), found: {group3:?}"
            );
        }
    }

    let fp = compiler.compile(
        "nvf_assets/nif_prepass.wesl",
        &[
            "PREPASS_PIPELINE",
            "DEPTH_PREPASS",
            "VISIBILITY_RANGE_DITHER",
            "FIRST_PERSON_DEPTH",
        ],
    );
    let fp_group3 = group_bindings(&fp, 3);
    assert!(
        fp_group3.is_empty(),
        "nif_prepass.wesl with FIRST_PERSON_DEPTH and !MAY_DISCARD must not bind @group(3), found: {fp_group3:?}"
    );
}

#[test]
fn alpha_discard_prepass_shaders_compile_with_material_group_bindings() {
    let mut compiler = Compiler::with_ambient_occlusion_hook();
    for shader in [
        "nvf_assets/nif_prepass.wesl",
        "nvf_assets/fade_prepass.wesl",
    ] {
        let compiled = compiler.compile(
            shader,
            &[
                "PREPASS_PIPELINE",
                "DEPTH_PREPASS",
                "VISIBILITY_RANGE_DITHER",
                "MAY_DISCARD",
            ],
        );
        let group3 = group_bindings(&compiled, 3);
        assert!(
            !group3.is_empty(),
            "{shader} with MAY_DISCARD should retain @group(3) material bindings"
        );
    }
}
