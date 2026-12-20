//! Hardcore Mode support across the Capital Wasteland (`Fallout3.esm`) for Native TTW
//! (`docs/design/native-ttw.md` §W2-D.3) [design].
//!
//! `Fallout3.esm` has no `DEHY`/`HUNG`/`SLPD` stage records, its `ALCH` food/water items
//! carry no Hunger/Dehydration effects, its `Stimpak` (`0x0001_5169`) is instant and heals
//! crippled limbs, and its `AMMO` records have `weight = 0.0`.
//!
//! Every entry point here is strictly gated on
//! `g.hardcore() && g.dual_rules().is_some_and(|r| r.hardcore_in_dc)` so single-game FO3,
//! single-game FNV, and `hardcore_in_dc == false` remain 100% untouched.

use crate::actor_values::{AGILITY, ENDURANCE, INTELLIGENCE, PERCEPTION, STRENGTH};
use crate::aid::{DEHYDRATION, HUNGER, SLEEP_DEPRIVATION};
use crate::data::IngestibleDef;
use crate::functions::actor as fa;
use crate::game::Game;
use crate::trace::EventKind;
use fnv_sim::forms::BaseData;
use fnv_sim::FormId;

/// Vanilla Fallout 3 Stimpak FormID (`ALCH` `Stimpak`, verified against `Fallout3.esm`).
pub const FO3_STIMPAK_FORM: FormId = FormId(0x0001_5169);

/// Duration (seconds) of a converted Hardcore Stimpak heal-over-time in DC (matches FNV).
pub const HARDCORE_STIMPAK_HOT_SECONDS: f64 = 6.0;

/// Dehydration reduction per sip from a world water source (sink/toilet/river/fountain).
pub const WATER_SOURCE_DEHYDRATION_DELTA: f64 = -120.0;

/// Synthetic `RPG_FORM_START` sub-window for Capital Wasteland Hardcore need stages
/// (`0xFE7D_C280..=0xFE7D_C28F`, strictly disjoint from bobblehead perks `0xFE7D_C100..`,
/// challenges `0xFE7D_C200..`, and dropboxes `0xFE7D_C300..`).
pub const SYNTHETIC_NEED_STAGE_BASE: u32 = 0xFE7D_C280;

/// Canonical 5-stage Hardcore need thresholds (`200, 400, 600, 800, 1000`).
pub const NEED_STAGE_THRESHOLDS: [u32; 5] = [200, 400, 600, 800, 1000];

/// One synthetic Hardcore need stage with its exact SPECIAL penalty and fatality flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyntheticNeedStage {
    pub stage_id: FormId,
    /// 1-based stage index (`1..=5`).
    pub stage_index: u8,
    pub threshold: u32,
    pub fatal: bool,
    /// SPECIAL penalties `(actor_value_code, delta)` applied while this stage holds.
    pub penalties: &'static [(u16, i32)],
}

const DEHY_S1: &[(u16, i32)] = &[(ENDURANCE, -1)];
const DEHY_S2: &[(u16, i32)] = &[(ENDURANCE, -2), (PERCEPTION, -1)];
const DEHY_S3: &[(u16, i32)] = &[(ENDURANCE, -2), (PERCEPTION, -2), (AGILITY, -1)];
const DEHY_S4: &[(u16, i32)] = &[(ENDURANCE, -3), (PERCEPTION, -2), (AGILITY, -2)];

const HUNG_S1: &[(u16, i32)] = &[(STRENGTH, -1)];
const HUNG_S2: &[(u16, i32)] = &[(STRENGTH, -2), (ENDURANCE, -1)];
const HUNG_S3: &[(u16, i32)] = &[(STRENGTH, -2), (ENDURANCE, -2), (INTELLIGENCE, -1)];
const HUNG_S4: &[(u16, i32)] = &[(STRENGTH, -3), (ENDURANCE, -2), (INTELLIGENCE, -2)];

const SLPD_S1: &[(u16, i32)] = &[(INTELLIGENCE, -1)];
const SLPD_S2: &[(u16, i32)] = &[(INTELLIGENCE, -1), (AGILITY, -1)];
const SLPD_S3: &[(u16, i32)] = &[(INTELLIGENCE, -2), (AGILITY, -2), (ENDURANCE, -1)];
const SLPD_S4: &[(u16, i32)] = &[(INTELLIGENCE, -3), (AGILITY, -2), (ENDURANCE, -2)];

/// Returns `true` when Capital Wasteland Hardcore extensions are active for `g`.
pub fn dc_hardcore_active(g: &Game) -> bool {
    g.hardcore() && g.dual_rules().is_some_and(|r| r.hardcore_in_dc)
}

/// Return the canonical 5 synthetic Hardcore stages for `DEHYDRATION`, `HUNGER`, or
/// `SLEEP_DEPRIVATION` [design].
pub fn synthetic_need_stages(code: u16) -> Option<[SyntheticNeedStage; 5]> {
    let (offset, s1, s2, s3, s4): (u32, _, _, _, _) = match code {
        DEHYDRATION => (0, DEHY_S1, DEHY_S2, DEHY_S3, DEHY_S4),
        HUNGER => (5, HUNG_S1, HUNG_S2, HUNG_S3, HUNG_S4),
        SLEEP_DEPRIVATION => (10, SLPD_S1, SLPD_S2, SLPD_S3, SLPD_S4),
        _ => return None,
    };
    Some([
        SyntheticNeedStage {
            stage_id: FormId(SYNTHETIC_NEED_STAGE_BASE + offset),
            stage_index: 1,
            threshold: NEED_STAGE_THRESHOLDS[0],
            fatal: false,
            penalties: s1,
        },
        SyntheticNeedStage {
            stage_id: FormId(SYNTHETIC_NEED_STAGE_BASE + offset + 1),
            stage_index: 2,
            threshold: NEED_STAGE_THRESHOLDS[1],
            fatal: false,
            penalties: s2,
        },
        SyntheticNeedStage {
            stage_id: FormId(SYNTHETIC_NEED_STAGE_BASE + offset + 2),
            stage_index: 3,
            threshold: NEED_STAGE_THRESHOLDS[2],
            fatal: false,
            penalties: s3,
        },
        SyntheticNeedStage {
            stage_id: FormId(SYNTHETIC_NEED_STAGE_BASE + offset + 3),
            stage_index: 4,
            threshold: NEED_STAGE_THRESHOLDS[3],
            fatal: false,
            penalties: s4,
        },
        SyntheticNeedStage {
            stage_id: FormId(SYNTHETIC_NEED_STAGE_BASE + offset + 4),
            stage_index: 5,
            threshold: NEED_STAGE_THRESHOLDS[4],
            fatal: true,
            penalties: s4,
        },
    ])
}

/// Returns the synthetic stage matching `stage_id`, if any.
pub fn synthetic_stage_by_id(code: u16, stage_id: FormId) -> Option<SyntheticNeedStage> {
    synthetic_need_stages(code)?.into_iter().find(|s| s.stage_id == stage_id)
}

/// Update the player's synthetic Hardcore stage for `code` when `Fallout3.esm` lacks
/// authored `DEHY`/`HUNG`/`SLPD` records. Reversible on recovery or disabling Hardcore.
pub fn update_synthetic_need_stage(g: &mut Game, code: u16) {
    let Some(stages) = synthetic_need_stages(code) else {
        return;
    };
    let p = FormId::PLAYER_REF;
    let active = dc_hardcore_active(g);
    let held = g.player.need_stages.get(&code).copied();
    let value = fa::actor_value(g, p, code).unwrap_or(0.0);
    let want = if active {
        stages.iter().rev().find(|s| value >= f64::from(g.stage_threshold(s.stage_id, s.threshold))).copied()
    } else {
        None
    };
    if want.map(|s| s.stage_id) == held {
        return;
    }

    // Undo penalties of the previously held synthetic stage.
    if let Some(old) = held.and_then(|id| synthetic_stage_by_id(code, id)) {
        for &(av_code, delta) in old.penalties {
            let change = crate::aid::ValueChange {
                code: av_code,
                kind: crate::aid::ChangeKind::Modifier,
                amount: f64::from(-delta),
                parts: false,
                limb: None,
                applied: 0.0,
                permanent_pool: false,
                suspended: false,
            };
            fa::change_effect_modifier(g, p, change, f64::from(-delta), |_| {});
        }
    }

    match want {
        Some(stage) => {
            g.player.need_stages.insert(code, stage.stage_id);
            for &(av_code, delta) in stage.penalties {
                let change = crate::aid::ValueChange {
                    code: av_code,
                    kind: crate::aid::ChangeKind::Modifier,
                    amount: f64::from(delta),
                    parts: false,
                    limb: None,
                    applied: 0.0,
                    permanent_pool: false,
                    suspended: false,
                };
                fa::change_effect_modifier(g, p, change, f64::from(delta), |_| {});
            }
            if stage.fatal {
                let hp = fa::actor_value(g, p, crate::actor_values::HEALTH).unwrap_or(0.0).max(0.0);
                if hp > 0.0 {
                    fa::add_damage(g, p, crate::actor_values::HEALTH, hp + 100.0);
                }
            }
        }
        None => {
            g.player.need_stages.remove(&code);
        }
    }

    g.emit(EventKind::NeedStage {
        actor: p,
        value: code,
        level: value,
        stage: want.map(|s| s.stage_id),
        spell: None,
    });
}

/// Classify a Fallout 3 `ALCH` item into `(hunger, dehydration, sleep)` need deltas.
///
/// Negative values **relieve** the need; positive values **increase** the need (matching
/// `Game::shift_need`). Returns `(0.0, 0.0, 0.0)` for chems/medicine without food/drink
/// semantics.
pub fn fo3_aid_need_deltas(edid: &str, name: &str, _def: &IngestibleDef) -> (f64, f64, f64) {
    let e = edid.trim().to_ascii_lowercase();
    let n = name.trim().to_ascii_lowercase();
    let has = |needle: &str| e.contains(needle) || n.contains(needle);

    // Pure medicine / chems do not affect Hardcore needs here.
    if has("stimpak")
        || has("radaway")
        || has("radx")
        || has("rad-x")
        || has("medx")
        || has("med-x")
        || has("buffout")
        || has("mentats")
        || has("psycho")
        || has("jet")
        || has("stealthboy")
        || has("doctorsbag")
        || has("doctor's bag")
        || has("bloodpack")
        || has("antivenom")
        || has("fixer")
    {
        return (0.0, 0.0, 0.0);
    }

    // Water & Aqua Pura.
    if has("aquapura") || has("aqua pura") || has("waterpurified") || has("purified water") {
        return (0.0, -250.0, 0.0);
    }
    if has("waterdirty") || has("dirty water") || has("waterirradiated") || has("river water") {
        return (0.0, -150.0, 0.0);
    }

    // Nuka-Cola hydrates moderately and reduces sleep deprivation slightly (caffeine).
    if has("nukacolaquantum") || has("nuka-cola quantum") || has("quantum") && has("nuka") {
        return (0.0, -120.0, -60.0);
    }
    if has("nukacola") || has("nuka-cola") || has("nuka cola") {
        return (0.0, -100.0, -40.0);
    }

    // Alcohol dehydrates slightly (FNV Hardcore parity).
    if has("beer") || has("scotch") || has("vodka") || has("whiskey") || has("wine") || has("moonshine") {
        return (0.0, 25.0, 0.0);
    }

    // Solid foods: cooked steaks/meats > packaged meals > snacks/fruits.
    if has("steak")
        || has("brahmin")
        || has("yaoguai")
        || has("yao guai")
        || has("mirelurk")
        || has("molerat")
        || has("mole rat")
        || has("roast")
        || has("casserole")
        || has("meat")
        || has("iguana")
        || has("squirrel")
        || has("noodle")
        || has("stew")
    {
        return (-220.0, 0.0, 0.0);
    }
    if has("cram")
        || has("blamco")
        || has("salisbury")
        || has("porknbeans")
        || has("pork n beans")
        || has("pork and beans")
        || has("dandyboy")
        || has("dandy boy")
        || has("instamash")
        || has("fancylad")
        || has("fancy lad")
        || has("sugarbombs")
        || has("sugar bombs")
        || has("strange") && has("pie")
    {
        return (-120.0, 0.0, 0.0);
    }
    if has("crisp")
        || has("gum")
        || has("bubblegum")
        || has("fresh")
        || has("apple")
        || has("pear")
        || has("carrot")
        || has("potato")
        || has("punga")
        || has("mungo")
        || has("snack")
        || has("sweetroll")
    {
        return (-40.0, 0.0, 0.0);
    }

    (0.0, 0.0, 0.0)
}

/// Apply one sip from a Capital Wasteland water source (sink, toilet, fountain, river).
/// No-op when DC Hardcore extensions are inactive.
pub fn apply_water_source_sip(g: &mut Game) -> f64 {
    if !dc_hardcore_active(g) {
        return 0.0;
    }
    g.shift_need(DEHYDRATION, WATER_SOURCE_DEHYDRATION_DELTA);
    g.update_need_stage(DEHYDRATION);
    WATER_SOURCE_DEHYDRATION_DELTA
}

/// Returns `true` when `item` is a Fallout 3 Stimpak (`0x0001_5169` or EDID `"Stimpak"`)
/// that should be converted into a 6-second Heal-over-Time without crippled limb healing.
///
/// Only intercepts when DC Hardcore is active AND the item lacks an authored duration>0
/// Health effect (so FNV's native Hardcore Stimpak runs its own ESM records untouched).
pub fn is_fo3_stimpak(g: &Game, item: FormId) -> bool {
    if !dc_hardcore_active(g) {
        return false;
    }
    let base = g.unclone(item);
    let matches_stimpak = base == FO3_STIMPAK_FORM
        || g.data
            .edid_of
            .get(&base)
            .is_some_and(|e| e.eq_ignore_ascii_case("Stimpak"));
    if !matches_stimpak {
        return false;
    }
    let has_duration_heal = g.data.effect_items.get(&base).is_some_and(|list| {
        list.iter().any(|e| {
            e.duration > 0
                && g.magic_effect_def(e.effect)
                    .is_some_and(|m| e.actor_value.or(m.actor_value) == Some(crate::actor_values::HEALTH))
        })
    });
    !has_duration_heal
}

/// Canonical Hardcore ammunition weight (lbs/round) for Fallout 3 `AMMO` records whose
/// ESM weight is `0.0` [design]. Strictly clamped within `0.015..=0.25` lbs/round.
pub fn canonical_ammo_weight(edid: &str, name: &str) -> f32 {
    let e = edid.trim().to_ascii_lowercase();
    let n = name.trim().to_ascii_lowercase();
    let has = |needle: &str| e.contains(needle) || n.contains(needle);

    let w: f32 = if has("mininuke") || has("mini nuke") || has("missile") || has("fatman") {
        0.25
    } else if has("308") || has("flamer") || has("fuel") || has("railway") || has("spike") {
        0.08
    } else if has("shotgun") || has("12ga") || has("20ga") || has("shell") || has("44") || has("magnum") {
        0.065
    } else if has("microfusion") || has("mfc") || has("alien") || has("energycell") || has("electroncharge") || has("ecp") {
        0.05
    } else if has("556") || has("5.56") || has("5mm") {
        0.035
    } else if has("10mm") || has("32") || has(".32") || has("9mm") {
        0.025
    } else if has("bb") || has("dart") {
        0.015
    } else {
        0.03
    };
    w.clamp(0.015, 0.25)
}

/// Assign canonical Hardcore ammo weights to zero-weight `AMMO` base forms inside `g`'s
/// runtime `FormStore` overlay when DC Hardcore is active. Returns the number of ammo
/// records updated.
pub fn apply_dc_hardcore_ammo_weights(g: &Game) -> usize {
    if !dc_hardcore_active(g) {
        return 0;
    }
    let ammo_ids: Vec<FormId> = g
        .world
        .forms
        .sigs
        .iter()
        .filter(|(_, sig)| **sig == *b"AMMO")
        .map(|(&id, _)| id)
        .filter(|&id| {
            g.world.forms.get(id).is_some_and(|b| {
                matches!(&b.data, BaseData::Item(it) if it.kind == fnv_sim::forms::ItemKind::Ammo && it.weight.unwrap_or(0.0) <= 0.0)
            })
        })
        .collect();

    let mut updated = 0usize;
    for id in ammo_ids {
        let Some(form_ref) = g.world.forms.get(id) else {
            continue;
        };
        let mut base = (*form_ref).clone();
        let BaseData::Item(ref mut item) = base.data else {
            continue;
        };
        let edid = base.edid.as_deref().unwrap_or("");
        let name = base.name.as_deref().unwrap_or("");
        item.weight = Some(canonical_ammo_weight(edid, name));
        g.world.forms.upsert_runtime_base(base);
        updated += 1;
    }
    updated
}
