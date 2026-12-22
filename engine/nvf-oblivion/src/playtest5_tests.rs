//! Human Playtest Round 5 regression tests (T223) covering:
//! - Bug 4: Oblivion MP3 voice decode (`with_byte_len`) + 48 kHz Lanczos-4 sinc resampling
//! - Bug 5: `PrisonCellChains01.NIF` Havok ragdoll auto-release & live player-bump swing
//! - Bug 6: RaceMenu Male -> Female FaceGen preset transition & preview rebuild trigger
//! - Bug 7: Khajiit head proportions (zero double `RACE.FGGS`) & `KhajiitBraid` clearance
//! - Bug 8: TES4 `MGEF.casting_sound` never mapped to looping `MagicEffectDef::effect_sound`
//! - Bug 9: `MQ01` pairwise living-NPC separation & Mythic Dawn `SPLO` bound weapon/armor resolution

use std::path::{Path, PathBuf};

use fnv_sim::FormId;

fn oblivion_data_dir() -> Option<PathBuf> {
    let p = std::env::var("NVF_OBLIVION_DATA").ok()?;
    let pb = PathBuf::from(p);
    if pb.join("Oblivion.esm").is_file() {
        Some(pb)
    } else if pb.join("Data").join("Oblivion.esm").is_file() {
        Some(pb.join("Data"))
    } else {
        None
    }
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn open_oblivion_vfs(data: &Path) -> fnv_vfs::Vfs {
    let bsas: Vec<String> = [
        "Oblivion - Meshes.bsa",
        "Oblivion - Misc.bsa",
        "Oblivion - Voices1.bsa",
        "Oblivion - Voices2.bsa",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    fnv_vfs::Vfs::open(data, &bsas).expect("open Oblivion VFS")
}

#[test]
fn bug4_sinc_resampler_preserves_sine_frequency_and_amplitude() {
    let in_rate = 44_100u32;
    let out_rate = 48_000u32;
    let freq = 440.0f64;
    let frames = 4410usize; // 0.1 s
    let samples: Vec<f32> = (0..frames)
        .map(|i| (std::f64::consts::TAU * freq * (i as f64) / f64::from(in_rate)).sin() as f32 * 0.5)
        .collect();
    let src = nvf_play::sfx::PcmSound::from_samples(samples, 1, in_rate);
    let dst = src.resampled(out_rate);
    assert_eq!(dst.channels(), 1);
    assert_eq!(dst.rate(), out_rate);
    assert!((dst.seconds() - 0.1).abs() < 0.002, "duration drift: {}", dst.seconds());
    let s = dst.samples();
    assert!(s.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
    let rms = (s.iter().map(|&v| f64::from(v) * f64::from(v)).sum::<f64>() / s.len() as f64).sqrt();
    let expected_rms = 0.5 / std::f64::consts::SQRT_2;
    assert!((rms - expected_rms).abs() < 0.01, "RMS drift: got {rms:.4} expected {expected_rms:.4}");
    // Count positive-going zero crossings across interior 80% to confirm exact pitch preservation.
    let lo = s.len() / 10;
    let hi = s.len() - lo;
    let crossings = s[lo..hi].windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
    let measured_hz = crossings as f64 / ((hi - lo) as f64 / f64::from(out_rate));
    assert!((measured_hz - freq).abs() < 15.0, "pitch shifted: {measured_hz:.1} Hz vs {freq} Hz");
}

#[test]
fn bug4_installed_oblivion_mp3_voices_decode_and_resample_cleanly() {
    let Some(data) = oblivion_data_dir() else { return };
    let vfs = open_oblivion_vfs(&data);
    for path in [
        r"sound\voice\oblivion.esm\dark elf\m\charactergen_chargentaunt2_0003334e_1.mp3",
        r"sound\voice\oblivion.esm\imperial\m\generic_hit_0002379c_1.mp3",
        r"sound\voice\oblivion.esm\imperial\m\generic_assault_00062500_1.mp3",
        r"sound\voice\oblivion.esm\imperial\m\nqdguard_greeting_0018bc8d_1.mp3",
        r"sound\voice\oblivion.esm\nord\m\crime_greeting_0002a370_1.mp3",
    ] {
        let bytes = vfs.read(path).expect("voice exists").expect("read voice");
        assert!(nvf_play::sfx::playable(&bytes).is_ok(), "{path} must be playable");
        let pcm = nvf_play::sfx::PcmSound::from_encoded(bytes).expect("decode Oblivion MP3");
        assert_eq!(pcm.channels(), 1, "{path} should be mono");
        assert!(matches!(pcm.rate(), 44_100 | 48_000), "{path} unexpected rate {}", pcm.rate());
        let dry_secs = pcm.seconds();
        let dry_rms = (pcm.samples().iter().map(|&v| f64::from(v) * f64::from(v)).sum::<f64>()
            / pcm.samples().len().max(1) as f64)
            .sqrt();
        let resampled = pcm.resampled(48_000);
        assert_eq!(resampled.rate(), 48_000);
        assert_eq!(resampled.channels(), 1);
        assert!((resampled.seconds() - dry_secs).abs() < 0.005);
        assert!(resampled.samples().iter().all(|v| v.is_finite() && v.abs() <= 1.0));
        let rs_rms = (resampled.samples().iter().map(|&v| f64::from(v) * f64::from(v)).sum::<f64>()
            / resampled.samples().len().max(1) as f64)
            .sqrt();
        assert!(
            (rs_rms - dry_rms).abs() / dry_rms.max(1e-6) < 0.02,
            "{path} resample RMS drifted: dry={dry_rms:.4} rs={rs_rms:.4}"
        );
    }
}

#[test]
fn bug5_prison_cell_chains_auto_release_and_swing_when_bumped() {
    let Some(data) = oblivion_data_dir() else { return };
    let vfs = open_oblivion_vfs(&data);
    let schema = fnv_nif::Schema::load_dir(&repo_root().join("schemas/nif")).expect("nif schema");
    let path = r"meshes\dungeons\chargen\prisoncellchains01.nif";
    let bytes = vfs.read(path).expect("chains exists").expect("read chains");
    let file = fnv_nif::NifFile::parse(&bytes, Some(&schema)).expect("parse chains");
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &schema);
    let rag = fnv_collide::ragdoll::ragdoll(&file, &dec);
    let dyn_n = rag.bodies.iter().filter(|b| b.object.motion == fnv_collide::Motion::Dynamic).count();
    let anchor_n = rag.bodies.len().saturating_sub(dyn_n);
    assert!(dyn_n >= 20, "expected >=20 dynamic chain links, got {dyn_n}");
    assert!(anchor_n >= 4, "expected >=4 static ceiling anchors, got {anchor_n}");
    assert!(
        crate::havok_objects::should_auto_release_oblivion_rig(dyn_n, anchor_n, rag.joints.len()),
        "PrisonCellChains01 must auto-release into live Havok ragdoll simulation"
    );

    // Simulate inside a real PhysWorld: anchor stays fixed while bumped dynamic chain swings!
    let mut phys = fnv_phys::PhysWorld::new(fnv_phys::PhysParams::default());
    let rag = std::sync::Arc::new(rag);
    let objs = fnv_nif::scene::scene_objects(&file, &dec);
    let mut world_pos_by_name = std::collections::HashMap::new();
    for o in &objs {
        if let Some(name) = &o.name {
            world_pos_by_name.insert(name.clone(), o.transform.translation);
        }
    }
    let poses: Vec<fnv_collide::Iso> = rag
        .bodies
        .iter()
        .map(|b| {
            let t = b
                .object
                .node
                .as_ref()
                .and_then(|n| world_pos_by_name.get(n))
                .copied()
                .unwrap_or([0.0; 3]);
            fnv_collide::Iso {
                translation: [t[0], t[1], t[2] + 200.0],
                rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            }
        })
        .collect();
    let start = fnv_phys::RagdollStart {
        form_id: 0x0008_5A45,
        ragdoll: &rag,
        scale: 1.0,
        nodes: &poses,
        velocity: [0.0; 3],
        parts: &[],
        asleep: false,
    };
    let report = phys.add_object_ragdoll(&start);
    assert_eq!(report.bodies, rag.bodies.len());
    assert!(report.joints >= 20);

    let dyn_idx = rag
        .bodies
        .iter()
        .position(|b| b.object.motion == fnv_collide::Motion::Dynamic)
        .unwrap();
    let before = phys.ragdoll_nodes(0x0008_5A45).unwrap()[dyn_idx].unwrap().translation;
    let dv = crate::havok_objects::player_fixture_bump_dv(
        before,
        8.0,
        [before[0] - 16.0, before[1], before[2] - 64.0],
        20.0,
        128.0,
        [180.0, 40.0, 0.0],
    )
    .expect("player bump should produce velocity impulse");
    assert!(phys.push_ragdoll(0x0008_5A45, before, dv));
    for _ in 0..10 {
        phys.step();
    }
    let after = phys.ragdoll_nodes(0x0008_5A45).unwrap()[dyn_idx].unwrap().translation;
    let moved = ((after[0] - before[0]).powi(2)
        + (after[1] - before[1]).powi(2)
        + (after[2] - before[2]).powi(2))
    .sqrt();
    assert!(moved > 1.0, "bumped hanging chain link should swing dynamically (moved={moved:.3})");
}

#[test]
fn bug5_well_rope_bucket_and_generic_tes4_constraints_swing() {
    let Some(data) = oblivion_data_dir() else { return };
    let vfs = open_oblivion_vfs(&data);
    let schema = fnv_nif::Schema::load_dir(&repo_root().join("schemas/nif")).expect("nif schema");

    // Verify all generic TES4 anchored-dynamic hanging props across constraint types:
    // - ropebucket01.nif: ImperialDungeon01 well rope + wooden bucket (bhkRagdollConstraint + bhkLimitedHingeConstraint)
    // - greymaresign.nif: tavern hanging sign (bhkLimitedHingeConstraint)
    // - shipflag01.nif: hanging banner/flag (bhkHingeConstraint)
    let cases = [
        (r"meshes\dungeons\chargen\ropebucket01.nif", 0x0004_981Cu32, 8usize, 1usize, 9usize),
        (r"meshes\clutter\lowerclass\greymaresign.nif", 0x0003_7E62u32, 1usize, 1usize, 1usize),
        (r"meshes\architecture\ships\shipflag01.nif", 0x0003_7E63u32, 1usize, 1usize, 1usize),
    ];

    for (path, form_id, min_dyn, min_anchor, min_joints) in cases {
        let bytes = vfs.read(path).expect("nif exists").expect("read nif");
        let file = fnv_nif::NifFile::parse(&bytes, Some(&schema)).expect("parse nif");
        let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &schema);
        let rag = fnv_collide::ragdoll::ragdoll(&file, &dec);
        assert!(
            rag.problems.is_empty(),
            "{path}: unexpected ragdoll problems: {:?}",
            rag.problems
        );
        let dyn_n = rag.bodies.iter().filter(|b| b.object.motion == fnv_collide::Motion::Dynamic).count();
        let anchor_n = rag.bodies.len().saturating_sub(dyn_n);
        assert!(dyn_n >= min_dyn, "{path}: expected >={min_dyn} dynamic bodies, got {dyn_n}");
        assert!(anchor_n >= min_anchor, "{path}: expected >={min_anchor} anchor bodies, got {anchor_n}");
        assert!(
            rag.joints.len() >= min_joints,
            "{path}: expected >={min_joints} joints, got {}",
            rag.joints.len()
        );
        assert!(
            crate::havok_objects::should_auto_release_oblivion_rig(dyn_n, anchor_n, rag.joints.len()),
            "{path} must auto-release into live Havok ragdoll simulation"
        );

        // Verify every body node exists in the NIF scene graph (required by swing_traps::let_go).
        let objs = fnv_nif::scene::scene_objects(&file, &dec);
        let mut world_pos_by_name = std::collections::HashMap::new();
        for o in &objs {
            if let Some(name) = &o.name {
                world_pos_by_name.insert(name.clone(), o.transform.translation);
            }
        }
        for (idx, b) in rag.bodies.iter().enumerate() {
            let name = b
                .object
                .node
                .as_deref()
                .unwrap_or_else(|| panic!("{path}: body {idx} has no node name"));
            assert!(
                world_pos_by_name.contains_key(name),
                "{path}: body {idx} node `{name}` missing from scene_objects"
            );
        }

        // Verify PhysWorld builds all bodies & joints and dynamic links swing on player bump while anchor stays fixed.
        let mut phys = fnv_phys::PhysWorld::new(fnv_phys::PhysParams::default());
        let rag = std::sync::Arc::new(rag);
        let poses: Vec<fnv_collide::Iso> = rag
            .bodies
            .iter()
            .map(|b| {
                let t = world_pos_by_name[b.object.node.as_deref().unwrap()];
                fnv_collide::Iso {
                    translation: [t[0], t[1], t[2] + 200.0],
                    rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                }
            })
            .collect();
        let start = fnv_phys::RagdollStart {
            form_id,
            ragdoll: &rag,
            scale: 1.0,
            nodes: &poses,
            velocity: [0.0; 3],
            parts: &[],
            asleep: false,
        };
        let report = phys.add_object_ragdoll(&start);
        assert_eq!(report.bodies, rag.bodies.len(), "{path}: all bodies must spawn");
        assert_eq!(report.joints, rag.joints.len(), "{path}: all joints must spawn");

        // Also explicitly confirm a BallAndSocket joint works through PhysWorld::add_object_ragdoll.
        let dyn_idx = rag
            .bodies
            .iter()
            .position(|b| b.object.motion == fnv_collide::Motion::Dynamic)
            .unwrap();
        let anchor_idx = rag
            .bodies
            .iter()
            .position(|b| b.object.motion != fnv_collide::Motion::Dynamic)
            .unwrap();
        let before_dyn = phys.ragdoll_nodes(form_id).unwrap()[dyn_idx].unwrap().translation;
        let before_anchor = phys.ragdoll_nodes(form_id).unwrap()[anchor_idx].unwrap().translation;
        let dv = crate::havok_objects::player_fixture_bump_dv(
            before_dyn,
            8.0,
            [before_dyn[0] - 16.0, before_dyn[1], before_dyn[2] - 64.0],
            20.0,
            128.0,
            [180.0, 40.0, 0.0],
        )
        .expect("player bump should produce velocity impulse");
        assert!(phys.push_ragdoll(form_id, before_dyn, dv));
        for _ in 0..10 {
            phys.step();
        }
        let nodes_after = phys.ragdoll_nodes(form_id).unwrap();
        let after_dyn = nodes_after[dyn_idx].unwrap().translation;
        let after_anchor = nodes_after[anchor_idx].unwrap().translation;
        let moved_dyn = ((after_dyn[0] - before_dyn[0]).powi(2)
            + (after_dyn[1] - before_dyn[1]).powi(2)
            + (after_dyn[2] - before_dyn[2]).powi(2))
        .sqrt();
        let moved_anchor = ((after_anchor[0] - before_anchor[0]).powi(2)
            + (after_anchor[1] - before_anchor[1]).powi(2)
            + (after_anchor[2] - before_anchor[2]).powi(2))
        .sqrt();
        assert!(moved_dyn > 1.0, "{path}: bumped dynamic prop must swing (moved={moved_dyn:.3})");
        assert!(moved_anchor < 0.05, "{path}: fixed anchor must remain stationary (moved={moved_anchor:.3})");
    }

    // Synthetic BallAndSocket check (since Oblivion - Meshes.bsa uses Ragdoll/LimitedHinge/Hinge/StiffSpring,
    // verify JointKind::Ball also builds and swings through add_object_ragdoll).
    let bucket_bytes = vfs
        .read(r"meshes\dungeons\chargen\ropebucket01.nif")
        .expect("bucket exists")
        .expect("read bucket");
    let file = fnv_nif::NifFile::parse(&bucket_bytes, Some(&schema)).expect("parse bucket");
    let dec = fnv_nif::scene::Decoded::new(&file, &bucket_bytes, &schema);
    let mut rag = fnv_collide::ragdoll::ragdoll(&file, &dec);
    for j in &mut rag.joints {
        j.kind = fnv_collide::ragdoll::JointKind::Ball;
    }
    let objs = fnv_nif::scene::scene_objects(&file, &dec);
    let world_pos_by_name: std::collections::HashMap<String, [f32; 3]> = objs
        .iter()
        .filter_map(|o| o.name.as_ref().map(|n| (n.clone(), o.transform.translation)))
        .collect();
    let poses: Vec<fnv_collide::Iso> = rag
        .bodies
        .iter()
        .map(|b| {
            let t = world_pos_by_name[b.object.node.as_deref().unwrap()];
            fnv_collide::Iso {
                translation: [t[0], t[1], t[2] + 200.0],
                rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            }
        })
        .collect();
    let mut phys = fnv_phys::PhysWorld::new(fnv_phys::PhysParams::default());
    let rag = std::sync::Arc::new(rag);
    let report = phys.add_object_ragdoll(&fnv_phys::RagdollStart {
        form_id: 0x0004_981D,
        ragdoll: &rag,
        scale: 1.0,
        nodes: &poses,
        velocity: [0.0; 3],
        parts: &[],
        asleep: false,
    });
    assert_eq!(report.bodies, rag.bodies.len());
    assert_eq!(report.joints, rag.joints.len());
    let dyn_idx = rag.bodies.iter().position(|b| b.object.motion == fnv_collide::Motion::Dynamic).unwrap();
    let before = phys.ragdoll_nodes(0x0004_981D).unwrap()[dyn_idx].unwrap().translation;
    assert!(phys.push_ragdoll(0x0004_981D, before, [120.0, 20.0, 0.0]));
    for _ in 0..10 {
        phys.step();
    }
    let after = phys.ragdoll_nodes(0x0004_981D).unwrap()[dyn_idx].unwrap().translation;
    let moved = ((after[0] - before[0]).powi(2) + (after[1] - before[1]).powi(2) + (after[2] - before[2]).powi(2)).sqrt();
    assert!(moved > 1.0, "BallAndSocket rope bucket must swing dynamically (moved={moved:.3})");
}

#[test]
fn bug6_and_bug7_facegen_sex_toggle_and_khajiit_head_proportions() {
    // 1. Pure fallback test (always runs even without installed BSAs): Male != Female delta.
    let empty_cat = fnv_actor::creator::Catalogue::default();
    let m_fb = fnv_actor::oblivion_facegen::default_oblivion_face_delta(&empty_cat, FormId(0x907), false);
    let f_fb = fnv_actor::oblivion_facegen::default_oblivion_face_delta(&empty_cat, FormId(0x907), true);
    assert_ne!(m_fb.fggs, f_fb.fggs, "fallback Male and Female FaceGen shapes must differ");
    assert_ne!(m_fb.fgts, f_fb.fgts, "fallback Male and Female FaceGen skin tints must differ");

    let Some(data) = oblivion_data_dir() else { return };
    let vfs = open_oblivion_vfs(&data);
    let nif_schema = fnv_nif::Schema::load_dir(&repo_root().join("schemas/nif")).expect("nif schema");
    let esm_schema = fnv_esm::Schema::load_dir(&repo_root().join("schemas/oblivion")).expect("esm schema");
    let esm_bytes = std::fs::read(data.join("Oblivion.esm")).expect("read Oblivion.esm");
    let plugin = fnv_esm::Plugin::parse(&esm_bytes, "Oblivion.esm".to_string()).expect("parse Oblivion.esm");
    let plugins = [plugin];
    let lo = fnv_esm::LoadOrder::new(&plugins).expect("lo");
    let forms = fnv_actor::records::ActorForms::build(&lo, &esm_schema);
    let catalogue = fnv_actor::creator::Catalogue::build(&forms, true);

    // 2. Bug 6: Imperial Male vs Female FaceGen own-deltas differ strongly on real Oblivion.esm.
    let imp_id = forms
        .races
        .iter()
        .find(|(_, r)| r.edid.as_deref() == Some("Imperial"))
        .map(|(id, _)| *id)
        .expect("Imperial race");
    let imp_m = fnv_actor::oblivion_facegen::default_oblivion_face_delta(&catalogue, imp_id, false);
    let imp_f = fnv_actor::oblivion_facegen::default_oblivion_face_delta(&catalogue, imp_id, true);
    let fggs_diff_l2: f64 = imp_m
        .fggs
        .iter()
        .zip(&imp_f.fggs)
        .map(|(a, b)| (a - b) * (a - b))
        .sum::<f64>()
        .sqrt();
    let fgts_diff_l2: f64 = imp_m
        .fgts
        .iter()
        .zip(&imp_f.fgts)
        .map(|(a, b)| (a - b) * (a - b))
        .sum::<f64>()
        .sqrt();
    assert!(fggs_diff_l2 > 1.0, "Imperial Male vs Female FGGS must clearly differ (L2={fggs_diff_l2:.3})");
    assert!(fgts_diff_l2 > 0.5, "Imperial Male vs Female FGTS must clearly differ (L2={fgts_diff_l2:.3})");

    // 3. Bug 7: Khajiit head + braid with own-delta + RACE.FGGS (single application!) keeps sane bbox & braid clearance.
    let kh_id = forms
        .races
        .iter()
        .find(|(_, r)| r.edid.as_deref() == Some("Khajiit"))
        .map(|(id, _)| *id)
        .expect("Khajiit race");
    let kh_race_fg = forms.races[&kh_id].facegen[0].as_ref().expect("Khajiit RACE.FGGS");
    let kh_own_m = fnv_actor::oblivion_facegen::default_oblivion_face_delta(&catalogue, kh_id, false);
    // Final effective coefficients applied by `Appearance::shape_facegen(true)` = own + race (NOT 2*race!).
    let eff_sym = fnv_actor::facegen::add_coefficients(&kh_own_m.fggs, &kh_race_fg.fggs);
    let eff_asym = fnv_actor::facegen::add_coefficients(&kh_own_m.fgga, &kh_race_fg.fgga);
    let doubled_sym = fnv_actor::facegen::add_coefficients(&kh_race_fg.fggs, &kh_race_fg.fggs);

    let load_verts_and_egm = |nif_path: &str, egm_path: &str| -> (Vec<[f32; 3]>, fnv_actor::facegen::Egm) {
        let nb = vfs.read(nif_path).expect("nif exists").expect("read nif");
        let nf = fnv_nif::NifFile::parse(&nb, Some(&nif_schema)).expect("parse nif");
        let dec = fnv_nif::scene::Decoded::new(&nf, &nb, &nif_schema);
        let objs = fnv_nif::scene::scene_objects(&nf, &dec);
        let verts = objs
            .iter()
            .filter(|o| !o.is_node)
            .find_map(|o| {
                let s = dec.blocks[o.block].as_ref().ok()?;
                let d = s.block_ref("data").and_then(|r| dec.get(r))?;
                let md = fnv_nif::scene::mesh_data(d);
                (!md.positions.is_empty()).then_some(md.positions)
            })
            .expect("mesh positions");
        let eb = vfs.read(egm_path).expect("egm exists").expect("read egm");
        let egm = fnv_actor::facegen::Egm::parse(&eb).expect("parse egm");
        (verts, egm)
    };
    let bbox = |pts: &[[f32; 3]]| -> ([f32; 3], [f32; 3]) {
        let (mut mn, mut mx) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for p in pts {
            for k in 0..3 {
                mn[k] = mn[k].min(p[k]);
                mx[k] = mx[k].max(p[k]);
            }
        }
        (mn, mx)
    };

    let (head_base, head_egm) = load_verts_and_egm(
        r"meshes\characters\khajiit\headkhajiit.nif",
        r"meshes\characters\khajiit\headkhajiit.egm",
    );
    let (braid_base, braid_egm) = load_verts_and_egm(
        r"meshes\characters\hair\khajiitbraid.nif",
        r"meshes\characters\hair\khajiitbraid.egm",
    );

    let mut head_fixed = head_base.clone();
    head_egm.apply(&mut head_fixed, &eff_sym, &eff_asym);
    let mut head_broken = head_base;
    head_egm.apply(&mut head_broken, &doubled_sym, &[]);

    let mut braid_fixed = braid_base;
    braid_egm.apply(&mut braid_fixed, &eff_sym, &eff_asym);

    let (hmn, hmx) = bbox(&head_fixed);
    let (_, bmx_broken) = bbox(&head_broken);
    let (bmn, bmx) = bbox(&braid_fixed);

    let x_span = hmx[0] - hmn[0];
    let y_span = hmx[1] - hmn[1];
    let aspect_yx = y_span / x_span.max(1e-3);
    assert!(
        hmx[1] < 13.6 && hmx[1] < bmx_broken[1] - 1.2,
        "fixed Khajiit snout Y_max ({:.2}) must stay sane and well below 2x-race bug ({:.2})",
        hmx[1],
        bmx_broken[1]
    );
    assert!(aspect_yx < 1.56, "Khajiit head Y/X aspect ratio ({aspect_yx:.2}) must not be elongated");
    assert!(
        bmx[0] > hmx[0] + 1.0 && bmn[0] < hmn[0] - 1.0,
        "KhajiitBraid outer X [{:.2}, {:.2}] must clear skull side X [{:.2}, {:.2}]",
        bmn[0],
        bmx[0],
        hmn[0],
        hmx[0]
    );
}

#[test]
fn bug8_oblivion_mgef_never_sets_looping_effect_sound_from_casting_sound() {
    let Some(data) = oblivion_data_dir() else { return };
    let esm_schema = fnv_esm::Schema::load_dir(&repo_root().join("schemas/oblivion")).expect("esm schema");
    let esm_bytes = std::fs::read(data.join("Oblivion.esm")).expect("read Oblivion.esm");
    let plugin = fnv_esm::Plugin::parse(&esm_bytes, "Oblivion.esm".to_string()).expect("parse Oblivion.esm");
    let plugins = [plugin];
    let lo = fnv_esm::LoadOrder::new(&plugins).expect("lo");
    let fn_path = repo_root().join("schemas/script/functions.json");
    let table = fnv_script::FunctionTable::load(&fn_path).expect("functions.json");
    let refs = fnv_sim::refs::RefTable::default();
    let game_data = fnv_game::data::GameData::build(&lo, &esm_schema, table, &serde_json::json!({}), &refs);
    let with_loop_sound = game_data
        .magic_effects
        .values()
        .filter(|m| m.effect_sound.is_some())
        .count();
    assert_eq!(
        with_loop_sound, 0,
        "TES4 MGEF one-shot casting_sound must never populate looping MagicEffectDef::effect_sound"
    );
}

#[test]
fn bug9_npc_separation_and_mythic_dawn_bound_combat_gear() {
    // 1. Pairwise living-NPC separation unstacks Glenroy & Assassin standing on the exact same spot
    //    without displacing dead or frozen actors.
    let mut sys = crate::ai::OblivionAiSystemState::default();
    let glenroy = FormId(0x0002_2D9D);
    let assassin = FormId(0x0002_6A90);
    let frozen_emperor = FormId(0x0002_2D9B);
    sys.npcs.insert(
        glenroy,
        crate::ai::OblivionNpcAiState {
            form_id: glenroy,
            cell_id: 0x0001_FBB9,
            pos: [100.0, 200.0, 0.0],
            ..Default::default()
        },
    );
    sys.npcs.insert(
        assassin,
        crate::ai::OblivionNpcAiState {
            form_id: assassin,
            cell_id: 0x0001_FBB9,
            pos: [100.0, 200.0, 0.0],
            ..Default::default()
        },
    );
    sys.npcs.insert(
        frozen_emperor,
        crate::ai::OblivionNpcAiState {
            form_id: frozen_emperor,
            cell_id: 0x0001_FBB9,
            pos: [100.0, 200.0, 0.0],
            ..Default::default()
        },
    );
    for _ in 0..15 {
        crate::ai::separate_overlapping_npcs(&mut sys, 0.1, |id| id == frozen_emperor);
    }
    let gp = sys.npcs[&glenroy].pos;
    let ap = sys.npcs[&assassin].pos;
    let ep = sys.npcs[&frozen_emperor].pos;
    let dist = (gp[0] - ap[0]).hypot(gp[1] - ap[1]);
    assert!(
        dist >= crate::ai::NPC_MIN_SEPARATION - 1.0,
        "stacked living NPCs must separate cleanly (dist={dist:.2})"
    );
    assert_eq!(ep, [100.0, 200.0, 0.0], "frozen NPC must not be displaced");

    // 2. Real Oblivion.esm Mythic Dawn SPLO bound spells resolve to real WEAP + ARMO items.
    let Some(data) = oblivion_data_dir() else { return };
    let esm_bytes = std::fs::read(data.join("Oblivion.esm")).expect("read Oblivion.esm");
    let plugin = fnv_esm::Plugin::parse(&esm_bytes, "Oblivion.esm".to_string()).expect("parse Oblivion.esm");
    let plugins = [plugin];
    let lo = fnv_esm::LoadOrder::new(&plugins).expect("lo");
    let magic = fnv_oblivion::magic::OblivionMagicData::load_from_load_order(&lo)
        .expect("load OblivionMagicData");
    let mace_md = crate::ai::bound_combat_items_for_spells(&[FormId(0x0003_E91B)], &magic);
    assert!(
        mace_md.iter().any(|id| magic.bound_items.get(id).is_some_and(|b| b.is_weapon)),
        "AbBoundArmorMaceMD must resolve a bound weapon (got {mace_md:?})"
    );
    assert!(
        mace_md.iter().any(|id| magic.bound_items.get(id).is_some_and(|b| !b.is_weapon)),
        "AbBoundArmorMaceMD must resolve bound Mythic Dawn armor (got {mace_md:?})"
    );
    let dagger_md = crate::ai::bound_combat_items_for_spells(&[FormId(0x0006_461C)], &magic);
    assert!(
        dagger_md.iter().any(|id| magic.bound_items.get(id).is_some_and(|b| b.is_weapon)),
        "AbBoundArmorDaggerMD must resolve a bound dagger (got {dagger_md:?})"
    );
}
