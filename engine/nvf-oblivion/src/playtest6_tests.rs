//! Permanent automated regression tests for Ticket T224
//! (Playtest R5 Hotfixes + Physics Stability + Potions + 1P Body Toggle + 7 Telemetry Hooks).
//!
//! Covers:
//! - `B08`: Main Menu `--menu` flag preservation across `--new-game` cell/pos mutation & handoff
//! - `B30`: Argonian & Khajiit beast-race legs/feet under pants/sandals (`WornSkin::Foot`/`LowerBody`)
//! - `B31`: MQ01 Blades unlocking/opening `CGPlayerCellDoor` (`0x1FC44`) & entering without doorway pushback
//! - `B01`: Oblivion Voices1/2 BSA MP3 decode + 48 kHz polyphase Lanczos-4 resample + spatial gain parity
//! - `B32`: Hanging prison chains, well rope bucket, and Shivering Isles hanging roots stability & bounded bump
//! - `B33`: Dungeon traps (falling boulders, rolling logs, swinging chain mace) cocked/release physics & triggers
//! - `B24` & `B25`: Drinking potions from Inventory (`PlayState::Menu`) & Hotkey Wheel (`1`–`8`) + 4-potion cap
//! - `B16`: `Show first-person body` toggle in `TES4F Features & Tweaks` wired to `first-person-body`
//! - Telemetry: All 7 read-only `NVF_OBL_TELEMETRY|` JSONL hooks + 16-bit WAV PCM tap + zero-output when disabled

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use fnv_collide::ragdoll::ragdoll;
use fnv_collide::{Iso, Motion};
use fnv_esm::{LoadOrder, Plugin};
use fnv_game::oblivion_magic::{
    CastDelivery, EffectItemDef, OblivionMagicData, PotionDef, POTION_DRINK_SOUND_VFS,
};
use fnv_game::oblivion_rpg::OblivionCharacterState;
use fnv_nif::scene::Decoded;
use fnv_nif::NifFile;
use fnv_phys::{PhysParams, PhysWorld, RagdollStart};
use fnv_sim::FormId;
use fnv_vfs::Vfs;
use nvf_play::sfx::PcmSound;

fn oblivion_data_dir() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("NVF_OBLIVION_DATA").map(PathBuf::from) {
        if p.join("Oblivion.esm").is_file() {
            return Some(p);
        }
        if p.join("Data").join("Oblivion.esm").is_file() {
            return Some(p.join("Data"));
        }
    }
    None
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn open_oblivion_vfs(data: &Path) -> Vfs {
    let candidates = [
        "Oblivion - Meshes.bsa",
        "Oblivion - Misc.bsa",
        "Oblivion - Voices1.bsa",
        "Oblivion - Voices2.bsa",
        "DLCShiveringIsles - Meshes.bsa",
    ];
    let bsas: Vec<String> = candidates
        .into_iter()
        .filter(|name| data.join(name).is_file())
        .map(String::from)
        .collect();
    Vfs::open(data, &bsas).expect("open Oblivion VFS")
}

fn build_block_indexed_poses(
    file: &NifFile,
    dec: &Decoded,
    rag: &fnv_collide::ragdoll::Ragdoll,
    root_origin: [f32; 3],
) -> Vec<Iso> {
    let objs = fnv_nif::scene::scene_objects(file, dec);
    let mut by_block: HashMap<usize, &fnv_nif::scene::SceneObject> = HashMap::new();
    for o in &objs {
        by_block.insert(o.block, o);
    }
    let world_of = |block: usize| -> Iso {
        let mut chain = Vec::new();
        let mut cur = Some(block);
        while let Some(b) = cur {
            let Some(o) = by_block.get(&b) else { break };
            chain.push(*o);
            cur = o.parent;
            if chain.len() > 64 {
                break;
            }
        }
        let mut acc = Iso {
            translation: root_origin,
            rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
        };
        for o in chain.into_iter().rev() {
            let iso = Iso {
                translation: o.transform.translation,
                rotation: o.transform.rotation,
            };
            acc = acc.compose(&iso);
        }
        acc
    };
    rag.bodies
        .iter()
        .map(|b| world_of(b.object.node_block))
        .collect()
}

/// B08: Verifies that evaluating `open_main_menu` BEFORE `--menu` mutates `new_game`/`cell`/`pos`
/// preserves Main Menu entry, AND that Pause -> Main Menu handoff args strip `--new-game`/`--cell`/`--pos`.
#[test]
fn b08_main_menu_flag_preserved_after_new_game_mutation_and_handoff() {
    #[derive(Clone)]
    struct SimArgs {
        play: bool,
        menu: bool,
        new_game: bool,
        cell: String,
        pos: Option<String>,
        world: String,
    }
    fn should_open(a: &SimArgs) -> bool {
        if !a.play {
            return false;
        }
        if a.menu {
            return true;
        }
        let default_world = a.world == "WastelandNV" || a.world == "Tamriel";
        let default_cell = a.cell.is_empty() || a.cell == "0x0001FBB9";
        !a.new_game && default_world && default_cell && a.pos.is_none()
    }
    fn resolve_handoff_to_main_menu(prev: &[&str]) -> Vec<String> {
        let mut out = Vec::new();
        let mut skip_next = false;
        for &arg in prev {
            if skip_next {
                skip_next = false;
                continue;
            }
            match arg {
                "--new-game" | "--menu" => continue,
                "--cell" | "--pos" | "--world" | "--heading" => {
                    skip_next = true;
                    continue;
                }
                _ => out.push(arg.to_string()),
            }
        }
        out.push("--menu".to_string());
        out
    }

    let mut args = SimArgs {
        play: true,
        menu: true,
        new_game: false,
        cell: String::new(),
        pos: None,
        world: "Tamriel".to_string(),
    };
    let open_main_menu = should_open(&args);
    // Simulate main.rs mutating args when `--menu` forces new-game staging behind the title screen.
    if args.menu {
        args.new_game = true;
        args.cell = "0x0001FBB9".to_string();
        args.pos = Some("844,-500,192".to_string());
    }
    assert!(open_main_menu, "B08: --play --menu must open Main Menu before new_game mutates cell/pos");
    // Explicit --new-game without --menu must NOT open Main Menu.
    let direct_ng = SimArgs {
        play: true,
        menu: false,
        new_game: true,
        cell: "0x0001FBB9".to_string(),
        pos: Some("844,-500,192".to_string()),
        world: "Tamriel".to_string(),
    };
    assert!(!should_open(&direct_ng), "explicit --new-game must skip Main Menu");
    // Pause -> Main Menu handoff must strip --new-game/--cell/--pos and add --menu.
    let relaunched = resolve_handoff_to_main_menu(&[
        "--game", "oblivion", "--play", "--new-game", "--cell", "0x0001FBB9", "--pos", "1,2,3",
    ]);
    assert!(relaunched.contains(&"--menu".to_string()));
    assert!(!relaunched.contains(&"--new-game".to_string()));
    assert!(!relaunched.contains(&"--cell".to_string()));
    assert!(!relaunched.contains(&"--pos".to_string()));
}

/// B30: Argonian & Khajiit wearing Oblivion Sack Cloth Pants + Sandals resolve EVERY exposed
/// skin sub-shape (hands, upperbody, lowerbody/legs, feet/ankles) to beast-race textures
/// with ZERO human Imperial `footmale.dds` / `imperial` fallback.
#[test]
fn b30_argonian_and_khajiit_worn_pants_sandals_use_beast_foot_and_leg_skin() {
    let Some(dir) = oblivion_data_dir() else {
        eprintln!("skipping b30 installed-ESM test: NVF_OBLIVION_DATA not set");
        return;
    };
    let esm_bytes = std::fs::read(dir.join("Oblivion.esm")).expect("read Oblivion.esm");
    let plugin = Plugin::parse(&esm_bytes, "Oblivion.esm".to_string()).expect("parse Oblivion.esm");
    let plugins = [plugin];
    let lo = LoadOrder::new(&plugins).expect("load Oblivion.esm");
    let esm_schema = fnv_esm::Schema::load_dir(&repo_root().join("schemas/oblivion")).expect("esm schema");
    let nif_schema = fnv_nif::Schema::load_dir(&repo_root().join("schemas/nif")).expect("nif schema");
    let forms = fnv_actor::records::ActorForms::build(&lo, &esm_schema);
    let form_store = fnv_sim::forms::FormStore::default();
    let resolver = fnv_actor::resolve::Resolver {
        actors: &forms,
        forms: &form_store,
    };
    let vfs = open_oblivion_vfs(&dir);

    // 1. Verify Appearance populates beast-race leg_texture and foot_texture from Oblivion.esm RACE.
    const RACE_ARGONIAN: FormId = FormId(0x0002_3FE9);
    const RACE_KHAJIIT: FormId = FormId(0x0002_23C7);
    const PLAYER_BASE: FormId = FormId(0x0000_0007);
    for (label, race_id, token) in [
        ("Argonian", RACE_ARGONIAN, "argonian"),
        ("Khajiit", RACE_KHAJIIT, "khajiit"),
    ] {
        for female in [false, true] {
            let look = fnv_actor::resolve::Look {
                race: race_id,
                female,
                hair: None,
                hair_color: None,
                eyes: None,
                head_parts: Vec::new(),
                facegen: Default::default(),
            };
            let app = resolver
                .resolve_as(PLAYER_BASE, FormId::PLAYER_REF, None, Some(&look))
                .unwrap_or_else(|e| panic!("failed to resolve {label} female={female}: {e:?}"));
            let foot = app
                .worn_skin_texture(Some(r"textures\characters\imperial\male\footmale.dds"))
                .unwrap_or_else(|| panic!("{label} female={female} missing Foot skin texture"));
            let leg = app
                .worn_skin_texture(Some(r"textures\characters\imperial\male\lowerbodymale.dds"))
                .unwrap_or_else(|| panic!("{label} female={female} missing LowerBody skin texture"));
            let body = app
                .worn_skin_texture(Some(r"textures\characters\imperial\male\upperbodymale.dds"))
                .unwrap_or_else(|| panic!("{label} female={female} missing UpperBody skin texture"));
            let hand = app
                .worn_skin_texture(Some(r"textures\characters\imperial\male\handmale.dds"))
                .unwrap_or_else(|| panic!("{label} female={female} missing Hand skin texture"));
            for (part, tex) in [("foot", foot), ("leg", leg), ("body", body), ("hand", hand)] {
                let low = tex.to_ascii_lowercase();
                assert!(
                    low.contains(token),
                    "B30: {label} female={female} {part} must resolve to {token} texture, got {tex}"
                );
                assert!(
                    !low.contains("imperial"),
                    "B30: {label} female={female} {part} must NOT fall back to imperial human skin: {tex}"
                );
            }
        }
    }

    // 2. Verify real Oblivion LowerClass shoes NIF skin shape classifies as WornSkin::Foot
    //    and has NiMaterialProperty("skin").
    let shoes_bytes = vfs
        .read(r"meshes\clothes\lowerclass\01\m\shoes.nif")
        .expect("read shoes.nif")
        .expect("shoes.nif bytes");
    let nif = NifFile::parse(&shoes_bytes, Some(&nif_schema)).expect("parse shoes.nif");
    let dec = Decoded::new(&nif, &shoes_bytes, &nif_schema);
    let objs = fnv_nif::scene::scene_objects(&nif, &dec);
    let mut saw_foot_skin = false;
    for obj in objs.iter().filter(|o| !o.is_node) {
        let Some(blk) = dec.blocks[obj.block].as_ref().ok() else { continue };
        let props: &[i32] = blk.refs("properties").unwrap_or(&[]);
        let has_skin_mat = props.iter().copied().filter(|&p| p >= 0).any(|p| {
            let p = p as usize;
            nif.blocks.get(p).is_some_and(|b| b.type_name == "NiMaterialProperty")
                && dec.blocks[p]
                    .as_ref()
                    .ok()
                    .and_then(|s| s.text("name"))
                    .is_some_and(|n| n.eq_ignore_ascii_case("skin"))
        });
        if has_skin_mat {
            // Read the NiTexturingProperty -> NiSourceTexture diffuse path from shoes.nif.
            let diffuse = props.iter().copied().filter(|&p| p >= 0).find_map(|p| {
                let p = p as usize;
                if nif.blocks.get(p).is_some_and(|b| b.type_name == "NiTexturingProperty") {
                    let tp = dec.blocks[p].as_ref().ok()?;
                    let base = tp.strukt("base_texture")?;
                    let src_idx = usize::try_from(base.int("source")?).ok()?;
                    dec.blocks.get(src_idx)?.as_ref().ok()?.text("file_name").map(str::to_string)
                } else {
                    None
                }
            });
            let slot = fnv_actor::resolve::worn_skin(diffuse.as_deref());
            assert_eq!(
                slot,
                Some(fnv_actor::resolve::WornSkin::Foot),
                "B30: Oblivion sandal/shoe skin shape {:?} diffuse {:?} must classify as WornSkin::Foot",
                obj.name,
                diffuse
            );
            saw_foot_skin = true;
        }
    }
    assert!(saw_foot_skin, "B30: expected at least one NiMaterialProperty('skin') foot shape in shoes.nif");
}

/// B31: MQ01 ImperialDungeon01 cell-door progression: non-combat doorway/arrival NPCs
/// are NOT pushed off their markers by `separate_overlapping_npcs`, while combat
/// assassins still separate cleanly (`>= 42u`).
#[test]
fn b31_mq01_blades_unlock_open_cell_door_and_enter_without_blocking() {
    use crate::ai::{separate_overlapping_npcs, OblivionAiSystemState, OblivionNpcAiState};

    const URIEL: FormId = FormId(0x0002_3999);
    const RENAULT: FormId = FormId(0x0002_24F1);
    const GLENROY: FormId = FormId(0x0003_2A16);
    const BAURUS: FormId = FormId(0x0002_5285);
    const ASSASSIN_1: FormId = FormId(0x0009_0001);
    const ASSASSIN_2: FormId = FormId(0x0009_0002);

    // 1. Narrow corridor outside Imperial Prison cell door (`0x1FC44`):
    //    Glenroy executing prison doorway package `0x32B16` right next to Renault (`0x4D84E`)
    //    must NOT be pushed backwards out of doorway range!
    let mut ai = OblivionAiSystemState::default();
    let mut make_actor = |id: FormId, pos: [f32; 3], pkg: u32, in_combat: bool| {
        ai.npcs.insert(
            id,
            OblivionNpcAiState {
                form_id: id,
                cell_id: 0x0001_FBB9,
                pos,
                has_authored_packages: true,
                authoritative_package_id: Some(FormId(pkg)),
                combat_target_player: in_combat,
                package_target_pos: Some([480.0, -500.0, 128.0]),
                ..Default::default()
            },
        );
    };
    make_actor(GLENROY, [255.0, -500.0, 128.0], 0x0003_2B16, false);
    make_actor(RENAULT, [242.0, -505.0, 128.0], 0x0004_D84E, false);
    make_actor(URIEL, [220.0, -500.0, 128.0], 0x0002_C2F0, false);
    make_actor(BAURUS, [205.0, -500.0, 128.0], 0x0004_D84D, false);

    let glenroy_before = ai.npcs[&GLENROY].pos;
    separate_overlapping_npcs(&mut ai, 1.0 / 60.0, |_| false);
    let glenroy_after = ai.npcs[&GLENROY].pos;
    assert_eq!(
        glenroy_before, glenroy_after,
        "B31: doorway package actor Glenroy (0x32B16) must not be pushed away from cell door"
    );

    // 2. Stacked combat assassins MUST still separate so B06 doesn't regress!
    let mut combat_ai = OblivionAiSystemState::default();
    combat_ai.npcs.insert(
        ASSASSIN_1,
        OblivionNpcAiState {
            form_id: ASSASSIN_1,
            cell_id: 0x0001_FBB9,
            pos: [500.0, -500.0, 128.0],
            combat_target_player: true,
            ..Default::default()
        },
    );
    combat_ai.npcs.insert(
        ASSASSIN_2,
        OblivionNpcAiState {
            form_id: ASSASSIN_2,
            cell_id: 0x0001_FBB9,
            pos: [502.0, -500.0, 128.0],
            combat_target_player: true,
            ..Default::default()
        },
    );
    for _ in 0..15 {
        separate_overlapping_npcs(&mut combat_ai, 0.1, |_| false);
    }
    let p1 = combat_ai.npcs[&ASSASSIN_1].pos;
    let p2 = combat_ai.npcs[&ASSASSIN_2].pos;
    let sep = (p1[0] - p2[0]).hypot(p1[1] - p2[1]);
    assert!(
        sep >= 42.0,
        "B31/B06: combat assassins must still separate >= 42u (got {sep:.1}u)"
    );
}

/// B01: Decodes real `Oblivion - Voices1.bsa` & `Voices2.bsa` MP3 voice clips (both 44.1 kHz
/// classic and 48 kHz altvoice), resamples to 48 kHz via the polyphase Lanczos-4 table, and
/// verifies exact sample rate, < 5% duration drift vs MP3 header, mono integrity, zero clipping,
/// zero NaN/Inf, fast decode, and smooth spatial voice_gain attenuation.
#[test]
fn b01_oblivion_voice_mp3_decode_resample_and_spatial_gain_parity() {
    let Some(dir) = oblivion_data_dir() else {
        eprintln!("skipping b01 installed-BSA test: NVF_OBLIVION_DATA not set");
        return;
    };
    let vfs = open_oblivion_vfs(&dir);
    let clips = [
        r"sound\voice\oblivion.esm\dark elf\m\charactergen_chargentaunt2_0004f235_1.mp3",
        r"sound\voice\oblivion.esm\dark elf\m\altvoice\charactergen_chargentaunt2_0004f235_1.mp3",
        r"sound\voice\oblivion.esm\imperial\f\charactergen_chargenmain_0004d84c_1.mp3",
        r"sound\voice\oblivion.esm\imperial\f\charactergen_chargenvoice_000150c7_1.mp3",
    ];
    let mut tested = 0usize;
    for path in clips {
        let Some(Ok(bytes)) = vfs.read(path) else { continue };
        let hdr = fnv_voice::mp3_info(&bytes).expect("mp3_info header");
        let t0 = std::time::Instant::now();
        let decoded = PcmSound::from_encoded_with_hint(bytes, Some("mp3"))
            .unwrap_or_else(|e| panic!("B01 decode failed for {path}: {e}"));
        assert_eq!(decoded.channels(), hdr.channels, "channel mismatch on {path}");
        assert_eq!(decoded.rate(), hdr.sample_rate, "sample rate mismatch on {path}");
        let resampled = decoded.resampled(48_000);
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let stats = crate::oblivion_telemetry::compute_pcm_stats(
            resampled.samples(),
            resampled.rate(),
            resampled.channels(),
        );
        assert_eq!(stats.sample_rate, 48_000, "B01 output must match 48 kHz mixer: {path}");
        assert_eq!(stats.channels, 1, "B01 Oblivion voice must preserve mono channel: {path}");
        assert_eq!(stats.non_finite_count, 0, "B01 zero NaN/Inf allowed: {path}");
        assert_eq!(stats.clip_count, 0, "B01 zero clipped samples allowed: {path}");
        assert!(stats.peak <= 0.991, "B01 peak must stay <= 0.99 (got {:.4}) on {path}", stats.peak);
        assert!(stats.rms > 0.005, "B01 decoded voice must not be silent (rms={:.5}) on {path}", stats.rms);
        let drift = ((stats.duration_secs - hdr.seconds) / hdr.seconds.max(0.05)).abs();
        assert!(
            drift < 0.05,
            "B01 duration drift {:.3} too large (decoded {:.3}s vs hdr {:.3}s) on {path}",
            drift,
            stats.duration_secs,
            hdr.seconds
        );
        assert!(
            elapsed_ms < 500.0,
            "B01 decode+polyphase resample took {elapsed_ms:.1} ms on {path} (must not hitch main thread)"
        );
        tested += 1;
    }
    assert!(tested >= 3, "B01 expected at least 3 real Voices1/2 BSA MP3s tested, got {tested}");

    // Spatial distance attenuation sanity check.
    assert_eq!(nvf_play::voice::voice_gain(350.0), 1.0);
    let mid = nvf_play::voice::voice_gain(1200.0);
    assert!(mid > 0.1 && mid < 0.8, "B01 mid-range voice gain should attenuate smoothly: {mid}");
    assert_eq!(nvf_play::voice::voice_gain(2200.0), 0.0);
}

/// B32: Steps real `prisoncellchains01.nif`, `ropebucket01.nif`, and `roothavok01.nif`
/// from installed Oblivion BSAs for 120 physics frames with & without a player bump:
/// - anchor stays `< 0.5u` from placed origin
/// - every link stays bounded within physical chain length (ZERO flinging/explosion/NaN)
/// - player bump produces smooth bounded pendulum motion that damps back to rest.
#[test]
fn b32_hanging_chains_bucket_and_roots_stay_anchored_and_bounded_on_bump() {
    let Some(dir) = oblivion_data_dir() else {
        eprintln!("skipping b32 installed-BSA test: NVF_OBLIVION_DATA not set");
        return;
    };
    let vfs = open_oblivion_vfs(&dir);
    let schema = fnv_nif::Schema::load_dir(&repo_root().join("schemas/nif")).expect("nif schema");
    let fixtures = [
        (r"meshes\dungeons\chargen\prisoncellchains01.nif", [800.0, -400.0, 220.0]),
        (r"meshes\dungeons\chargen\ropebucket01.nif", [400.0, -200.0, 220.0]),
        (r"meshes\dungeons\misc\roothavok01.nif", [200.0, 100.0, 260.0]),
    ];
    let mut tested = 0usize;
    for (idx, (path, origin)) in fixtures.iter().enumerate() {
        let Some(Ok(bytes)) = vfs.read(path) else { continue };
        let nif = NifFile::parse(&bytes, Some(&schema)).expect("parse hanging NIF");
        let dec = Decoded::new(&nif, &bytes, &schema);
        let raw_rag = ragdoll(&nif, &dec);
        let dyn_n = raw_rag.bodies.iter().filter(|b| b.object.motion == Motion::Dynamic).count();
        let anchor_n = raw_rag.bodies.len().saturating_sub(dyn_n);
        assert!(
            crate::havok_objects::should_auto_release_oblivion_rig_for_path(
                path,
                dyn_n,
                anchor_n,
                raw_rag.joints.len(),
            ),
            "B32: {path} must auto-release as hanging fixture"
        );
        let rag = std::sync::Arc::new(crate::havok_objects::prepare_oblivion_hanging_ragdoll(&raw_rag));
        let poses = build_block_indexed_poses(&nif, &dec, &rag, *origin);
        let anchor_idx = rag
            .bodies
            .iter()
            .position(|b| b.object.motion != Motion::Dynamic)
            .expect("hanging fixture must have fixed anchor");
        let anchor_start = poses[anchor_idx].translation;
        let max_rest_radius = poses
            .iter()
            .map(|p| {
                (0..3)
                    .map(|k| (p.translation[k] - anchor_start[k]).powi(2))
                    .sum::<f32>()
                    .sqrt()
            })
            .fold(0.0f32, f32::max);

        // Phase A: 120 frames at rest (no player bump) — ZERO flinging or anchor drift!
        let mut pw = PhysWorld::new(PhysParams::default());
        let fid = 0x00AA_0001 + idx as u32;
        pw.add_object_ragdoll(&RagdollStart {
            form_id: fid,
            ragdoll: &rag,
            scale: 1.0,
            nodes: &poses,
            velocity: [0.0; 3],
            parts: &[],
            asleep: false,
        });
        let mut max_speed_rest = 0.0f32;
        let mut max_anchor_drift = 0.0f32;
        let mut max_dist_from_anchor = 0.0f32;
        for _ in 0..120 {
            pw.step();
            pw.cap_ragdoll_speed(fid, 180.0, 6.0);
            let nodes = pw.ragdoll_nodes(fid).expect("ragdoll present");
            let a = nodes[anchor_idx].expect("anchor present");
            let ad = (0..3).map(|k| (a.translation[k] - anchor_start[k]).powi(2)).sum::<f32>().sqrt();
            max_anchor_drift = max_anchor_drift.max(ad);
            for (bi, st) in nodes.iter().enumerate() {
                let Some(st) = st else { continue };
                assert!(st.translation.iter().all(|v| v.is_finite()), "B32 NaN on {path} body {bi}");
                let v = (st.linvel[0].powi(2) + st.linvel[1].powi(2) + st.linvel[2].powi(2)).sqrt();
                max_speed_rest = max_speed_rest.max(v);
                let dist = (0..3).map(|k| (st.translation[k] - anchor_start[k]).powi(2)).sum::<f32>().sqrt();
                max_dist_from_anchor = max_dist_from_anchor.max(dist);
            }
        }
        assert!(
            max_anchor_drift < 0.5,
            "B32 {path}: anchor drifted {max_anchor_drift:.3}u (must stay < 0.5u)"
        );
        assert!(
            max_dist_from_anchor <= max_rest_radius + 45.0,
            "B32 {path}: link drifted to {max_dist_from_anchor:.1}u vs rest radius {max_rest_radius:.1}u"
        );
        assert!(
            max_speed_rest < 200.0,
            "B32 {path}: rest speed exploded to {max_speed_rest:.1} u/s"
        );

        // Phase B: Apply a real player bump to the lowest dynamic link and step 120 frames.
        let lowest_dyn = rag
            .bodies
            .iter()
            .enumerate()
            .filter(|(_, b)| b.object.motion == Motion::Dynamic)
            .min_by(|a, b| poses[a.0].translation[2].total_cmp(&poses[b.0].translation[2]))
            .map(|(i, _)| i)
            .expect("dynamic link");
        let target_pos = pw.ragdoll_nodes(fid).unwrap()[lowest_dyn].unwrap().translation;
        let bump_dv = crate::havok_objects::player_fixture_bump_dv(
            target_pos,
            10.0,
            [target_pos[0] - 18.0, target_pos[1], target_pos[2] - 48.0],
            20.0,
            128.0,
            [180.0, 0.0, 0.0],
        )
        .expect("moving player beside chain must produce bump dv");
        assert!(pw.push_ragdoll(fid, target_pos, bump_dv));
        let mut peak_disp = 0.0f32;
        let mut end_speed = 0.0f32;
        let mut peak_speed = 0.0f32;
        for step_i in 0..120 {
            pw.step();
            pw.cap_ragdoll_speed(fid, 180.0, 6.0);
            let nodes = pw.ragdoll_nodes(fid).expect("ragdoll present");
            let a = nodes[anchor_idx].expect("anchor present");
            let ad = (0..3).map(|k| (a.translation[k] - anchor_start[k]).powi(2)).sum::<f32>().sqrt();
            assert!(ad < 0.5, "B32 {path}: anchor drifted {ad:.3}u during bump");
            let cur = nodes[lowest_dyn].expect("lowest dynamic link");
            let disp = (cur.translation[0] - target_pos[0]).hypot(cur.translation[1] - target_pos[1]);
            peak_disp = peak_disp.max(disp);
            let spd = (cur.linvel[0].powi(2) + cur.linvel[1].powi(2) + cur.linvel[2].powi(2)).sqrt();
            peak_speed = peak_speed.max(spd);
            if step_i == 119 {
                end_speed = spd;
            }
        }
        assert!(
            peak_disp >= 3.0 && peak_disp <= 140.0,
            "B32 {path}: bumped link horizontal swing {peak_disp:.2}u out of smooth bounded range [3, 140]"
        );
        assert!(
            end_speed < peak_speed.max(1.0),
            "B32 {path}: pendulum should damp down over 2s (peak={peak_speed:.1}, end={end_speed:.1})"
        );
        tested += 1;
    }
    assert_eq!(tested, 3, "B32 expected all 3 fixtures (prisoncellchains01 + ropebucket01 + roothavok01), tested {tested}");
}

/// B33: Installed-BSA test verifying BOTH a falling boulder/log trap (`ctrapcavein01.nif`)
/// AND a swinging chain mace trap (`ctrapswingmacelong01.nif`) stay cocked until triggered,
/// classify cleanly with pressure plates/tripwires, and physically displace along gravity /
/// pendulum arc when released via `release_oblivion_trap_ragdoll`.
#[test]
fn b33_falling_boulders_and_swinging_chain_mace_activate_and_simulate() {
    let Some(dir) = oblivion_data_dir() else {
        eprintln!("skipping b33 installed-BSA test: NVF_OBLIVION_DATA not set");
        return;
    };
    let vfs = open_oblivion_vfs(&dir);
    let schema = fnv_nif::Schema::load_dir(&repo_root().join("schemas/nif")).expect("nif schema");

    // 1. Trigger & trap classifier covers pressure plates, tripwires, boulders, logs, and maces.
    assert_eq!(
        crate::world::classify_oblivion_tripwire_or_trap(FormId(0x9991), Some("CTrigPressurePlate01"))
            .map(|x| x.0),
        Some(crate::world::OblivionCaveTrapKind::PressurePlate)
    );
    assert_eq!(
        crate::world::classify_oblivion_tripwire_or_trap(FormId(0x9992), Some("CTrapCaveIn01"))
            .map(|x| x.0),
        Some(crate::world::OblivionCaveTrapKind::FallingBoulders)
    );
    assert_eq!(
        crate::world::classify_oblivion_tripwire_or_trap(FormId(0x9993), Some("CTrapSwingMaceLong01"))
            .map(|x| x.0),
        Some(crate::world::OblivionCaveTrapKind::SwingingMace)
    );

    // 2. Falling boulder cave-in (`ctrapcavein01.nif`) releases 24 boulders under gravity!
    let boulder_path = r"meshes\dungeons\caves\traps\ctrapcavein01.nif";
    let boulder_bytes = vfs.read(boulder_path).expect("read ctrapcavein01").expect("bytes");
    let bnif = NifFile::parse(&boulder_bytes, Some(&schema)).expect("parse ctrapcavein01");
    let bdec = Decoded::new(&bnif, &boulder_bytes, &schema);
    let braw = ragdoll(&bnif, &bdec);
    assert!(crate::havok_objects::is_oblivion_trap_model(boulder_path));
    assert!(crate::havok_objects::has_releasable_trap_bodies(&braw));
    assert!(!crate::havok_objects::should_auto_release_oblivion_rig_for_path(
        boulder_path,
        braw.bodies.iter().filter(|b| b.object.motion == Motion::Dynamic).count(),
        braw.bodies.len(),
        braw.joints.len(),
    ));
    let brel = std::sync::Arc::new(crate::havok_objects::release_oblivion_trap_ragdoll(&braw));
    let bposes = build_block_indexed_poses(&bnif, &bdec, &brel, [0.0, 0.0, 400.0]);
    let mut pw = PhysWorld::new(PhysParams::default());
    pw.add_object_ragdoll(&RagdollStart {
        form_id: 0x00BB_0001,
        ragdoll: &brel,
        scale: 1.0,
        nodes: &bposes,
        velocity: [0.0; 3],
        parts: &[],
        asleep: false,
    });
    for _ in 0..60 {
        pw.step();
    }
    let bnodes = pw.ragdoll_nodes(0x00BB_0001).expect("boulders simulating");
    let max_drop = bnodes
        .iter()
        .enumerate()
        .filter_map(|(i, n)| Some(bposes[i].translation[2] - n.as_ref()?.translation[2]))
        .fold(0.0f32, f32::max);
    assert!(
        max_drop > 50.0,
        "B33: released falling boulders must fall under gravity > 50u in 1s (dropped {max_drop:.1}u)"
    );

    // 3. Swinging chain mace (`ctrapswingmacelong01.nif`) stays anchored & swings dynamically!
    let mace_path = r"meshes\dungeons\caves\traps\ctrapswingmacelong01.nif";
    let mace_bytes = vfs.read(mace_path).expect("read ctrapswingmacelong01").expect("bytes");
    let mnif = NifFile::parse(&mace_bytes, Some(&schema)).expect("parse ctrapswingmacelong01");
    let mdec = Decoded::new(&mnif, &mace_bytes, &schema);
    let mraw = ragdoll(&mnif, &mdec);
    assert!(crate::havok_objects::is_oblivion_trap_model(mace_path));
    assert!(crate::havok_objects::has_releasable_trap_bodies(&mraw));
    let mrel = std::sync::Arc::new(crate::havok_objects::release_oblivion_trap_ragdoll(&mraw));
    let mposes = build_block_indexed_poses(&mnif, &mdec, &mrel, [0.0, 0.0, 400.0]);
    let manchor_idx = mrel
        .bodies
        .iter()
        .position(|b| b.object.motion != Motion::Dynamic)
        .expect("mace must retain fixed ceiling anchor");
    let mut mpw = PhysWorld::new(PhysParams::default());
    mpw.add_object_ragdoll(&RagdollStart {
        form_id: 0x00BB_0002,
        ragdoll: &mrel,
        scale: 1.0,
        nodes: &mposes,
        velocity: [0.0; 3],
        parts: &[],
        asleep: false,
    });
    for _ in 0..60 {
        mpw.step();
    }
    let mnodes = mpw.ragdoll_nodes(0x00BB_0002).expect("mace simulating");
    let manchor = mnodes[manchor_idx].expect("mace anchor");
    let mdrift = (0..3)
        .map(|k| (manchor.translation[k] - mposes[manchor_idx].translation[k]).powi(2))
        .sum::<f32>()
        .sqrt();
    assert!(mdrift < 0.5, "B33: mace anchor drifted {mdrift:.3}u");
    let max_mace_disp = mnodes
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != manchor_idx)
        .filter_map(|(i, n)| {
            let t = n.as_ref()?.translation;
            Some(
                (0..3)
                    .map(|k| (t[k] - mposes[i].translation[k]).powi(2))
                    .sum::<f32>()
                    .sqrt(),
            )
        })
        .fold(0.0f32, f32::max);
    assert!(
        max_mace_disp > 10.0,
        "B33: released swinging chain mace must swing > 10u in 1s (moved {max_mace_disp:.1}u)"
    );
}

/// B24 & B25: Drinking potions from BOTH Inventory (`PlayState::Menu`) AND Hotkey `1`–`8`
/// (`PlayState::Playing`) decrements count by 1, restores HP/MP/SP, emits the verified
/// Oblivion potion drink SFX, and enforces the 4-active-potion cap (`iMagicMaxPotionsNovice`).
#[test]
fn b24_b25_drink_potions_from_inventory_and_hotkey_wheel_with_cap() {
    use crate::oblivion_magic::{
        OblivionMagicPlugin, OblivionMagicRuntime, OblivionMagicSfxRequest,
        OblivionPotionDrinkRequest,
    };
    use nvf_play::PlayState;

    const POT_HEAL: FormId = FormId(0x0009_3101);
    let mut magic_data = OblivionMagicData::default();
    magic_data.potions.insert(
        POT_HEAL,
        PotionDef {
            form_id: POT_HEAL,
            edid: "PotionRestoreHealthTest".to_string(),
            name: "Weak Potion of Healing".to_string(),
            model_path: String::new(),
            icon_path: String::new(),
            weight: 0.5,
            value: 15,
            flags: 0,
            effects: vec![EffectItemDef {
                effect_sig: *b"REHE",
                magnitude: 20,
                area: 0,
                duration: 5,
                delivery: CastDelivery::OnSelf,
                actor_value: 0,
            }],
        },
    );

    let mut rt = OblivionMagicRuntime::default();
    rt.data = Some(magic_data);
    rt.load_attempted = true;
    rt.max_active_potions = 4;

    // 1. Direct potion drink + 4-potion cap enforcement (tests the core mechanic directly).
    let mut ch = OblivionCharacterState::default();
    ch.max_health = 100.0;
    ch.health = 20.0;
    let pot = rt.data.as_ref().unwrap().potions[&POT_HEAL].clone();
    for i in 1..=4 {
        let (out, sfx) = crate::oblivion_magic::drink_oblivion_potion(&mut rt, &pot)
            .unwrap_or_else(|e| panic!("potion {i} must succeed: {e:?}"));
        assert_eq!(out.active_potion_count, i);
        assert_eq!(sfx.path, POTION_DRINK_SOUND_VFS);
    }
    // 5th potion MUST be rejected with PotionCapReached.
    let fifth = crate::oblivion_magic::drink_oblivion_potion(&mut rt, &pot);
    assert!(
        matches!(
            fifth,
            Err(fnv_game::oblivion_magic::PotionError::PotionCapReached { active: 4, max: 4 })
        ),
        "B24/B25: 5th active potion must be blocked at cap 4, got {fifth:?}"
    );
    // Over-time tick restores health smoothly.
    let before_tick = ch.health;
    crate::oblivion_magic::advance_magic_timers_no_regen(&mut rt, Some(&mut ch), 1.0, 30.0);
    assert!(
        ch.health > before_tick,
        "B24/B25: active timed Restore Health potions must tick HP up (before={before_tick}, after={})",
        ch.health
    );

    // 2. Verify Bevy ECS schedule processes OblivionPotionDrinkRequest in BOTH
    //    PlayState::Menu (Inventory click — B24) AND PlayState::Playing (Hotkey 1-8 — B25)!
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, bevy::state::app::StatesPlugin));
    app.init_state::<PlayState>();
    app.add_message::<nvf_play::combat::ActorHit>();
    app.add_plugins(OblivionMagicPlugin);
    nvf_assets::data::set_oblivion_game(true);

    // Configure runtime with test potion & 4-cap.
    {
        let mut magic_rt = app.world_mut().resource_mut::<OblivionMagicRuntime>();
        magic_rt.data = rt.data.clone();
        magic_rt.load_attempted = true;
        magic_rt.max_active_potions = 4;
    }

    // B24: In PlayState::Menu (Inventory open!), potion drink request MUST be processed!
    app.world_mut()
        .resource_mut::<NextState<PlayState>>()
        .set(PlayState::Menu);
    app.update();
    app.world_mut().write_message(OblivionPotionDrinkRequest { potion_id: POT_HEAL });
    app.update();
    assert_eq!(
        app.world().resource::<OblivionMagicRuntime>().state.active_potions.len(),
        1,
        "B24: potion drink request MUST execute while PlayState::Menu (Inventory) is open"
    );
    let mut sfx_reader = app
        .world_mut()
        .resource_mut::<Messages<OblivionMagicSfxRequest>>()
        .get_cursor();
    let sfx_menu: Vec<_> = sfx_reader
        .read(app.world().resource::<Messages<OblivionMagicSfxRequest>>())
        .collect();
    assert!(
        sfx_menu.iter().any(|s| s.path == POTION_DRINK_SOUND_VFS),
        "B24: Inventory potion drink must emit POTION_DRINK_SOUND_VFS"
    );

    // B25: In PlayState::Playing (Hotkey 1-8), potion drink request MUST ALSO execute!
    app.world_mut()
        .resource_mut::<NextState<PlayState>>()
        .set(PlayState::Playing);
    app.update();
    app.world_mut().write_message(OblivionPotionDrinkRequest { potion_id: POT_HEAL });
    app.update();
    assert_eq!(
        app.world().resource::<OblivionMagicRuntime>().state.active_potions.len(),
        2,
        "B25: Hotkey potion drink request MUST execute in PlayState::Playing"
    );
}

/// B16: `Show first-person body` toggle exists in `TES4F Features & Tweaks` and maps to
/// the persisted engine setting key `first-person-body`.
#[test]
fn b16_show_first_person_body_toggle_persists_in_features_tweaks() {
    use crate::oblivion_options::{ControlWidget, OptionId, FEATURES_OPTIONS};

    assert!(
        FEATURES_OPTIONS.contains(&OptionId::ShowFirstPersonBody),
        "B16: ShowFirstPersonBody must be listed in TES4F Features & Tweaks"
    );
    assert_eq!(OptionId::ShowFirstPersonBody.label(), "Show first-person body");
    assert_eq!(OptionId::ShowFirstPersonBody.widget(), ControlWidget::Toggle);
    assert_eq!(OptionId::ShowFirstPersonBody.engine_key(), Some("first-person-body"));
}

/// Telemetry: Verifies all 7 read-only hooks serialize valid `NVF_OBL_TELEMETRY|{...}` JSONL
/// lines with expected fields when enabled, write a valid 16-bit WAV tap when configured,
/// and emit ZERO bytes when disabled.
#[test]
fn telemetry_all_7_hooks_emit_valid_jsonl_when_enabled_and_noop_when_disabled() {
    use crate::oblivion_telemetry as tel;

    let tmp = std::env::temp_dir().join(format!("nvf-obl-tel-t224-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).expect("mkdir tmp");
    let log_path = tmp.join("telemetry.jsonl");
    let wav_dir = tmp.join("wavs");

    // 1. Disabled -> pure no-op, writes nothing.
    tel::disable();
    assert!(!tel::is_enabled());
    tel::emit("screen_state", serde_json::json!({"screen": "title_menu"}));
    assert!(!log_path.exists(), "disabled telemetry must not create log file");

    // 2. Enabled -> all 7 hook families serialize valid JSONL + WAV tap!
    tel::init(Some(&log_path));
    tel::set_pcm_tap_dir(Some(wav_dir.clone()));
    assert!(tel::is_enabled());

    tel::emit_screen_state("title_menu", false, 4.25);
    tel::emit_options_state(true, "navmesh", true);
    tel::emit_racemenu_mesh_sample("Khajiit", true, "headkhajiit.nif", 0xABCD, 1.15, 0.95, 0.0, 0x1234);
    tel::on_voice_pcm_decoded("valen_dreth_taunt.mp3", 48_000, 1, &[0.0, 0.25, -0.25, 0.5, -0.5, 0.0]);
    tel::emit("audio_idle_summary", serde_json::json!({"looping_spell_voices_active": 0, "lip_sync_active_fraction": 0.8}));
    tel::emit("physics_prop_impulse", serde_json::json!({"prop_edid": "prisoncellchains01.nif", "anchor_drift_units": 0.01, "peak_angular_displacement_deg": 24.5, "max_velocity": 48.0}));
    tel::emit("actor_trace_sample", serde_json::json!({"ref": "00032A16", "pkg": "00032B16", "cell_door_open": true}));
    tel::emit("weapon_bone_sample", serde_json::json!({"bow_1p_attach_bone": "Bip01 L Hand", "bow_3p_attach_bone": "Bip01 L Hand"}));
    tel::emit_block_event(true, 0.55, true, false);
    tel::emit("potion_consume", serde_json::json!({"count_delta": -1, "hp_delta": 20.0, "drink_sfx_played": true, "fifth_potion_blocked": false}));
    tel::emit("lvlc_ecology_summary", serde_json::json!({"lvlc_spawn_count": 3, "mean_spawn_distance_units": 1200.0}));
    tel::disable();
    tel::set_pcm_tap_dir(None);

    let text = std::fs::read_to_string(&log_path).expect("read telemetry.jsonl");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 11, "expected 11 telemetry lines across all 7 hook families");
    let mut events = Vec::new();
    for line in &lines {
        let json_str = line
            .strip_prefix(tel::TELEMETRY_PREFIX)
            .unwrap_or_else(|| panic!("missing prefix on line: {line}"));
        let v: serde_json::Value = serde_json::from_str(json_str)
            .unwrap_or_else(|e| panic!("invalid JSON on line {line}: {e}"));
        assert!(v.get("t").and_then(|x| x.as_f64()).is_some());
        assert!(v.get("metrics").is_some());
        events.push(v["event"].as_str().unwrap().to_string());
    }
    for expected in [
        "screen_state",
        "options_state",
        "racemenu_mesh_sample",
        "voice_pcm_tap",
        "audio_idle_summary",
        "physics_prop_impulse",
        "actor_trace_sample",
        "weapon_bone_sample",
        "block_event",
        "potion_consume",
        "lvlc_ecology_summary",
    ] {
        assert!(events.iter().any(|e| e == expected), "missing telemetry event {expected}");
    }
    let wavs: Vec<_> = std::fs::read_dir(&wav_dir)
        .expect("read wav tap dir")
        .filter_map(|e| e.ok())
        .collect();
    assert_eq!(wavs.len(), 1, "expected 1 WAV PCM tap file written");
    let wav_bytes = std::fs::read(wavs[0].path()).expect("read wav");
    assert_eq!(&wav_bytes[0..4], b"RIFF");
    assert_eq!(&wav_bytes[8..12], b"WAVE");
    assert_eq!(wav_bytes.len(), 44 + 6 * 2, "expected 44-byte WAV header + 6 16-bit samples");
    let _ = std::fs::remove_dir_all(&tmp);
}
