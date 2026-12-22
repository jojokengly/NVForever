//! Oblivion (TES4) FaceGen appearance, hair tinting, and `.lip` viseme morph helpers.
//!
//! Verified against `Oblivion.esm` and the Oblivion BSAs (Wave 8 asset manifest):
//! - All 2,482 `NPC_` records store `HCLR` as `RGB0` (`[r, g, b, pad]` with `pad == 0`).
//!   Unlike FNV's unclamped `2.0 * c / 255.0` sRGB doubling in
//!   `engine/nvforever/src/actors.rs`, Oblivion applies direct clamped RGB tinting so
//!   neutral gray hair (such as Emperor Uriel Septim's `[159, 154, 151, 0]`) stays neutral
//!   instead of blowing out above `1.0`.
//! - FaceGen coefficient subrecords are `FGGS` = 200 bytes (50 LE `f32`), `FGGA` = 120 bytes
//!   (30 LE `f32`), and `FGTS` = 200 bytes (50 LE `f32`).
//! - Oblivion `.lip` animations run at 30 FPS (`[documented: docs/spec-notes/lipsync.md §2.4]`).
//!
//! This module stays crate-local to `fnv-actor` (no `fnv-voice` dependency): callers in
//! `engine/nvforever` pass sampled `(channel, weight)` slices directly.

use std::collections::BTreeMap;

use crate::facegen::{add_coefficients, Egm, Egt};
use crate::records::FaceGen;
use crate::tri::{label_aliases, Tri};

/// Symmetric geometry FaceGen coefficient count (`FGGS`, 200 bytes of LE `f32`).
pub const OBLIVION_FGGS_COUNT: usize = 50;
/// Asymmetric geometry FaceGen coefficient count (`FGGA`, 120 bytes of LE `f32`).
pub const OBLIVION_FGGA_COUNT: usize = 30;
/// Symmetric texture FaceGen coefficient count (`FGTS`, 200 bytes of LE `f32`).
pub const OBLIVION_FGTS_COUNT: usize = 50;

/// Byte length of an Oblivion `FGGS` subrecord (`50 × 4`).
pub const OBLIVION_FGGS_BYTES: usize = OBLIVION_FGGS_COUNT * 4;
/// Byte length of an Oblivion `FGGA` subrecord (`30 × 4`).
pub const OBLIVION_FGGA_BYTES: usize = OBLIVION_FGGA_COUNT * 4;
/// Byte length of an Oblivion `FGTS` subrecord (`50 × 4`).
pub const OBLIVION_FGTS_BYTES: usize = OBLIVION_FGTS_COUNT * 4;

/// Playback rate of Oblivion/Bethesda `.lip` animation frames
/// `[documented: docs/spec-notes/lipsync.md §2.4]`.
pub const OBLIVION_LIP_FPS: f32 = 30.0;
/// Upper clamp applied to resolved `.lip` viseme morph weights `[design]`.
pub const OBLIVION_MAX_VISEME_WEIGHT: f32 = 1.0;

/// Tolerance for treating a FaceGen coefficient as neutral zero `[design]`.
const FACEGEN_NEUTRAL_EPSILON: f64 = 1e-6;

/// How an actor's `HCLR` RGB value is mapped to a hair tint multiplier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HairTintMode {
    /// Existing FNV path: unclamped `2.0 * channel / 255.0` in sRGB space before
    /// converting to linear (`engine/nvforever/src/actors.rs`).
    FnvUnclampedLegacy,
    /// Oblivion path: normalized `channel / 255.0` strictly clamped to `[0.0, 1.0]`
    /// before converting to linear with the IEC 61966-2-1 transfer function.
    OblivionClampedSrgb,
}

/// Select the hair tint mode for the active game data.
pub fn hair_tint_mode(oblivion: bool) -> HairTintMode {
    if oblivion {
        HairTintMode::OblivionClampedSrgb
    } else {
        HairTintMode::FnvUnclampedLegacy
    }
}

/// Decode a TES4 `HCLR` 4-byte subrecord as `RGB0`.
///
/// Oblivion stores `R = raw[0]`, `G = raw[1]`, `B = raw[2]`, and ignores the unused
/// padding byte `raw[3]` (`0` across all 2,482 `NPC_` records in `Oblivion.esm`).
pub fn decode_tes4_hclr(raw: [u8; 4]) -> Option<[u8; 3]> {
    Some([raw[0], raw[1], raw[2]])
}

/// IEC 61966-2-1 sRGB-to-linear transfer function for a single channel.
///
/// Non-finite and non-positive values return `0.0` so callers never receive `NaN`.
/// Values above `1.0` are converted with the extended power curve so the legacy FNV
/// unclamped `2.0 * c / 255.0` path matches `Color::srgb(...).to_linear()`.
pub fn srgb_to_linear(c: f32) -> f32 {
    if !c.is_finite() || c <= 0.0 {
        return 0.0;
    }
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Convert an `HCLR` RGB triplet into sRGB tint multipliers using `mode`.
pub fn hair_tint_rgb_srgb_for_mode(hclr: [u8; 3], mode: HairTintMode) -> [f32; 3] {
    match mode {
        HairTintMode::OblivionClampedSrgb => {
            hclr.map(|c| (f32::from(c) / 255.0).clamp(0.0, 1.0))
        }
        HairTintMode::FnvUnclampedLegacy => hclr.map(|c| 2.0 * f32::from(c) / 255.0),
    }
}

/// Convert an `HCLR` RGB triplet into sRGB tint multipliers.
///
/// - `oblivion == true`: normalized to `[0.0, 1.0]` with no `2×` blow-out.
/// - `oblivion == false`: preserves FNV's unclamped `2.0 * c / 255.0` formula.
pub fn hair_tint_rgb_srgb(hclr: [u8; 3], oblivion: bool) -> [f32; 3] {
    hair_tint_rgb_srgb_for_mode(hclr, hair_tint_mode(oblivion))
}

/// Convert an `HCLR` RGB triplet into linear-space tint multipliers.
pub fn hair_tint_rgb_linear(hclr: [u8; 3], oblivion: bool) -> [f32; 3] {
    hair_tint_rgb_srgb(hclr, oblivion).map(srgb_to_linear)
}

/// Multiply a linear hair texture RGB sample by the actor's `HCLR` hair tint.
///
/// When `oblivion == true`, inputs and outputs are sanitized and clamped to `[0.0, 1.0]`,
/// preserving luminance neutrality whenever `tex_rgb` and `hclr` are neutral gray.
/// When `oblivion == false`, performs the unclamped legacy FNV multiply unchanged.
pub fn apply_hair_texture_tint(tex_rgb: [f32; 3], hclr: [u8; 3], oblivion: bool) -> [f32; 3] {
    let tint = hair_tint_rgb_linear(hclr, oblivion);
    if oblivion {
        [
            (sanitize_f32(tex_rgb[0]).clamp(0.0, 1.0) * tint[0]).clamp(0.0, 1.0),
            (sanitize_f32(tex_rgb[1]).clamp(0.0, 1.0) * tint[1]).clamp(0.0, 1.0),
            (sanitize_f32(tex_rgb[2]).clamp(0.0, 1.0) * tint[2]).clamp(0.0, 1.0),
        ]
    } else {
        [
            tex_rgb[0] * tint[0],
            tex_rgb[1] * tint[1],
            tex_rgb[2] * tint[2],
        ]
    }
}

fn sanitize_f32(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

fn sanitize_f64(v: f64) -> f64 {
    if v.is_finite() { v } else { 0.0 }
}

fn sanitized_prefix(src: &[f64], max_len: usize) -> Vec<f64> {
    src.iter().take(max_len).copied().map(sanitize_f64).collect()
}

fn combine_and_fit(a: &[f64], b: &[f64], target_len: usize) -> Vec<f64> {
    let a_clean: Vec<f64> = a.iter().copied().map(sanitize_f64).collect();
    let b_clean: Vec<f64> = b.iter().copied().map(sanitize_f64).collect();
    let mut out = add_coefficients(&a_clean, &b_clean);
    out.truncate(target_len);
    out.resize(target_len, 0.0);
    for v in &mut out {
        *v = sanitize_f64(*v);
    }
    out
}

/// Decode exactly `expected_count` little-endian `f32` FaceGen coefficients into `f64`.
///
/// Returns `None` if `bytes.len()` does not equal `expected_count * 4` (or overflows).
/// Non-finite floats (`NaN`, `±inf`) are replaced with `0.0`.
pub fn decode_facegen_floats(bytes: &[u8], expected_count: usize) -> Option<Vec<f64>> {
    let need = expected_count.checked_mul(4)?;
    if bytes.len() != need {
        return None;
    }
    let out = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| {
            let v = f32::from_le_bytes(*chunk);
            if v.is_finite() { f64::from(v) } else { 0.0 }
        })
        .collect();
    Some(out)
}

/// Decode Oblivion `FGGS` (200 B), `FGGA` (120 B), and `FGTS` (200 B) subrecords.
///
/// Returns `None` when all three inputs are `None`, or when any present slice has the
/// wrong byte length. Omitted optional arrays stay empty, matching `FaceGen`'s reader.
pub fn decode_oblivion_facegen(
    fggs: Option<&[u8]>,
    fgga: Option<&[u8]>,
    fgts: Option<&[u8]>,
) -> Option<FaceGen> {
    if fggs.is_none() && fgga.is_none() && fgts.is_none() {
        return None;
    }
    let decoded_fggs = match fggs {
        Some(bytes) => decode_facegen_floats(bytes, OBLIVION_FGGS_COUNT)?,
        None => Vec::new(),
    };
    let decoded_fgga = match fgga {
        Some(bytes) => decode_facegen_floats(bytes, OBLIVION_FGGA_COUNT)?,
        None => Vec::new(),
    };
    let decoded_fgts = match fgts {
        Some(bytes) => decode_facegen_floats(bytes, OBLIVION_FGTS_COUNT)?,
        None => Vec::new(),
    };
    Some(FaceGen {
        fggs: decoded_fggs,
        fgga: decoded_fgga,
        fgts: decoded_fgts,
    })
}

/// Sum a race's default FaceGen coefficients with an NPC's own coefficients, using
/// [`add_coefficients`], and fit the result to Oblivion's `50 / 30 / 50` lengths.
///
/// Non-finite inputs and overflowing sums are replaced with `0.0`.
pub fn merge_oblivion_facegen(race_default: &FaceGen, npc_own: &FaceGen) -> FaceGen {
    FaceGen {
        fggs: combine_and_fit(&race_default.fggs, &npc_own.fggs, OBLIVION_FGGS_COUNT),
        fgga: combine_and_fit(&race_default.fgga, &npc_own.fgga, OBLIVION_FGGA_COUNT),
        fgts: combine_and_fit(&race_default.fgts, &npc_own.fgts, OBLIVION_FGTS_COUNT),
    }
}

/// Apply Oblivion symmetric (`FGGS`) and asymmetric (`FGGA`) `.egm` morphs to a copy of
/// `base_positions`.
///
/// Returns an unchanged copy if `base_positions.len() != egm.vertices` or if any mode
/// scale is non-finite. Non-finite coefficients are treated as `0.0`.
pub fn apply_oblivion_facegen_to_positions(
    base_positions: &[[f32; 3]],
    egm: &Egm,
    fg: &FaceGen,
) -> Vec<[f32; 3]> {
    let mut out = base_positions.to_vec();
    if base_positions.is_empty()
        || base_positions.len() > egm.vertices
        || egm.modes.iter().any(|(s, _)| !s.is_finite())
    {
        return out;
    }
    let sym = sanitized_prefix(&fg.fggs, OBLIVION_FGGS_COUNT);
    let asym = sanitized_prefix(&fg.fgga, OBLIVION_FGGA_COUNT);
    if base_positions.len() == egm.vertices {
        egm.apply(&mut out, &sym, &asym);
    } else {
        let mut padded = vec![[0.0f32; 3]; egm.vertices];
        padded[..base_positions.len()].copy_from_slice(base_positions);
        egm.apply(&mut padded, &sym, &asym);
        out.copy_from_slice(&padded[..base_positions.len()]);
    }
    out
}

/// Compute an Oblivion per-texel skin tint offset from an `.egt` file and `FGTS` weights.
///
/// Returns `None` if the `.egt` has zero dimensions or any non-finite mode scale.
pub fn oblivion_skin_offset(egt: &Egt, fg: &FaceGen) -> Option<Vec<[f32; 3]>> {
    if egt.rows == 0 || egt.columns == 0 || egt.modes.iter().any(|(s, _)| !s.is_finite()) {
        return None;
    }
    let sym = sanitized_prefix(&fg.fgts, OBLIVION_FGTS_COUNT);
    Some(egt.offset(&sym, &[]))
}

/// Return `true` when every FaceGen coefficient is finite and within `1e-6` of zero.
pub fn has_neutral_facegen(fg: &FaceGen) -> bool {
    let neutral = |slice: &[f64]| {
        slice
            .iter()
            .all(|v| v.is_finite() && v.abs() <= FACEGEN_NEUTRAL_EPSILON)
    };
    neutral(&fg.fggs) && neutral(&fg.fgga) && neutral(&fg.fgts)
}

/// Compute a canonical Oblivion per-(race, sex) **own-delta** [`FaceGen`] (relative to
/// `RACE.facegen`, NEVER duplicating `RACE.facegen` into the actor's own coefficients!).
///
/// Oblivion `RACE` records share one head mesh (`HeadHuman.nif` / `HeadKhajiit.nif`) and
/// one shared `RACE.facegen` across both sexes, with zero `Is CharGen Face Preset` NPCs.
/// Taking the per-coefficient median across authored `(race, female)` NPCs in
/// `catalogue.faces` (excluding `Player 0x7`) yields:
/// 1. Distinct, authentic Male vs. Female facial geometry & complexion on shared head meshes;
/// 2. Zero double-application of beast-race `RACE.FGGS` (Khajiit/Argonian proportions match
///    authored Cyrodiil NPCs rather than 2× stretched snouts);
/// 3. Clean fallback differentiation when no authored faces are loaded.
pub fn default_oblivion_face_delta(
    catalogue: &crate::creator::Catalogue,
    race: fnv_sim::FormId,
    female: bool,
) -> FaceGen {
    let mut pool: Vec<&FaceGen> = catalogue
        .faces
        .iter()
        .filter(|f| f.npc != fnv_sim::FormId::PLAYER_BASE && f.race == race && f.female == female)
        .map(|f| &f.facegen)
        .collect();
    if pool.is_empty() {
        pool = catalogue
            .faces
            .iter()
            .filter(|f| f.npc != fnv_sim::FormId::PLAYER_BASE && f.female == female)
            .map(|f| &f.facegen)
            .collect();
    }
    let median_vec = |len: usize, pick: fn(&FaceGen) -> &[f64]| -> Vec<f64> {
        if pool.is_empty() {
            return vec![0.0; len];
        }
        let mut vals = Vec::with_capacity(pool.len());
        (0..len)
            .map(|i| {
                vals.clear();
                for fg in &pool {
                    let v = pick(fg).get(i).copied().unwrap_or(0.0);
                    vals.push(sanitize_f64(v));
                }
                vals.sort_by(f64::total_cmp);
                let mid = vals.len() / 2;
                if vals.len() % 2 == 1 {
                    vals[mid]
                } else {
                    0.5 * (vals[mid - 1] + vals[mid])
                }
            })
            .collect()
    };
    let mut out = FaceGen {
        fggs: median_vec(OBLIVION_FGGS_COUNT, |f| &f.fggs),
        fgga: vec![0.0; OBLIVION_FGGA_COUNT],
        fgts: median_vec(OBLIVION_FGTS_COUNT, |f| &f.fgts),
    };
    if pool.is_empty() && female {
        // Deterministic feminine fallback delta when no ESM NPCs are loaded (e.g. unit tests).
        out.fggs[0] = -0.35;
        out.fggs[1] = 0.65;
        out.fggs[3] = -0.40;
        out.fgts[0] = -0.45;
        out.fgts[1] = 0.35;
    }
    out
}

/// One sampled `.lip` channel weight supplied by a caller outside `fnv-actor`.
#[derive(Debug, Clone, PartialEq)]
pub struct LipVisemeWeight {
    pub channel: String,
    pub weight: f32,
}

/// A `.lip` weight resolved onto an actual morph or modifier label inside a `.tri` file.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedMorphTarget {
    pub morph_name: String,
    pub weight: f32,
}

fn find_tri_label<'a>(tri: &'a Tri, alias: &str) -> Option<&'a str> {
    if let Some(m) = tri.morph(alias) {
        return Some(m.label.as_str());
    }
    tri.modifier(alias).map(|m| m.label.as_str())
}

/// Resolve sampled `.lip` `(channel, weight)` pairs against a head part's `.tri` targets.
///
/// - When `oblivion == false`, returns an empty `Vec`.
/// - Resolves phoneme/modifier names through [`label_aliases`] (e.g. `Eee` ↔ `Ee`,
///   `SquintLeft` ↔ `EyeSquintLeft`).
/// - Drops non-finite or zero weights, clamps positive weights to
///   `[0.0, OBLIVION_MAX_VISEME_WEIGHT]`, and deduplicates keeping the max weight per
///   canonical `.tri` morph name.
pub fn resolve_lip_morphs_for_tri(
    tri: &Tri,
    channels: &[(&str, f32)],
    oblivion: bool,
) -> Vec<ResolvedMorphTarget> {
    if !oblivion {
        return Vec::new();
    }
    let mut best: BTreeMap<String, f32> = BTreeMap::new();
    for &(channel, raw_weight) in channels {
        if !raw_weight.is_finite() {
            continue;
        }
        let weight = raw_weight.clamp(0.0, OBLIVION_MAX_VISEME_WEIGHT);
        if weight == 0.0 {
            continue;
        }
        for alias in label_aliases(channel) {
            if let Some(canonical) = find_tri_label(tri, alias) {
                best.entry(canonical.to_string())
                    .and_modify(|existing| {
                        if weight > *existing {
                            *existing = weight;
                        }
                    })
                    .or_insert(weight);
                break;
            }
        }
    }
    best.into_iter()
        .map(|(morph_name, weight)| ResolvedMorphTarget { morph_name, weight })
        .collect()
}

fn modifier_is_in_bounds(tri: &Tri, morph_name: &str) -> bool {
    if tri.morph(morph_name).is_some() {
        return true;
    }
    let Some(m) = tri.modifier(morph_name) else {
        return false;
    };
    let Some(end_target) = m.first_target.checked_add(m.indices.len()) else {
        return false;
    };
    end_target <= tri.positions.len()
        && m.indices.iter().all(|&i| (i as usize) < tri.positions.len())
}

/// Apply resolved `.lip` morph weights to a copy of `base` vertex positions.
///
/// Missing morph names, non-finite weights/deltas, and out-of-bounds indices are skipped
/// safely without panicking.
pub fn apply_lip_morphs_to_positions(
    base: &[[f32; 3]],
    tri: &Tri,
    resolved: &[ResolvedMorphTarget],
) -> Vec<[f32; 3]> {
    let mut out = base.to_vec();
    for target in resolved {
        if !target.weight.is_finite() {
            continue;
        }
        let weight = target.weight.clamp(0.0, OBLIVION_MAX_VISEME_WEIGHT);
        if weight == 0.0 || !modifier_is_in_bounds(tri, &target.morph_name) {
            continue;
        }
        let Some(displacements) = tri.displacements(&target.morph_name, None) else {
            continue;
        };
        for (vertex_index, delta) in displacements {
            if !delta[0].is_finite() || !delta[1].is_finite() || !delta[2].is_finite() {
                continue;
            }
            if let Some(pos) = out.get_mut(vertex_index as usize) {
                pos[0] += weight * delta[0];
                pos[1] += weight * delta[1];
                pos[2] += weight * delta[2];
            }
        }
    }
    out
}

/// Map a voice audio path (`.mp3`, `.wav`, `.ogg`, or `.lip`) to its sibling `.lip` path
/// with a lowercase `.lip` extension.
///
/// Only replaces an extension after the last path separator (`\` or `/`), so directory
/// names such as `Oblivion.esm\` are preserved intact.
pub fn lip_path_for_voice(voice_path: &str) -> String {
    let trimmed = voice_path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let sep = trimmed.rfind(['\\', '/']);
    let dot = trimmed.rfind('.').filter(|&i| sep.is_none_or(|s| i > s));
    if let Some(i) = dot {
        let ext = &trimmed[i + 1..];
        if ext.eq_ignore_ascii_case("mp3")
            || ext.eq_ignore_ascii_case("wav")
            || ext.eq_ignore_ascii_case("ogg")
            || ext.eq_ignore_ascii_case("lip")
        {
            return format!("{}.lip", &trimmed[..i]);
        }
    }
    format!("{trimmed}.lip")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tri::tests::tri_bytes;

    fn bytes_from_f32s(values: &[f32]) -> Vec<u8> {
        let mut out = Vec::with_capacity(values.len() * 4);
        for v in values {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out
    }

    fn channel_spread(rgb: [f32; 3]) -> f32 {
        let max = rgb[0].max(rgb[1]).max(rgb[2]);
        let min = rgb[0].min(rgb[1]).min(rgb[2]);
        max - min
    }

    #[test]
    fn decodes_w8_named_npc_hclr_rgb0_bytes() {
        // Exact HCLR values from the Wave 8.0 Oblivion.esm asset manifest.
        let cases = [
            ("UrielSeptim", [0x9f, 0x9a, 0x97, 0x00], [159, 154, 151]),
            ("Martin", [0x38, 0x26, 0x1b, 0x00], [56, 38, 27]),
            ("ArenaFan1", [0xe3, 0x94, 0x1c, 0x00], [227, 148, 28]),
            ("Jauffre", [0x70, 0x69, 0x63, 0x00], [112, 105, 99]),
            ("Baurus", [0x1f, 0x1f, 0x1f, 0x00], [31, 31, 31]),
            ("LucienLachance", [0x21, 0x1f, 0x1f, 0x00], [33, 31, 31]),
            ("ValenDreth", [0x7e, 0x7e, 0x7e, 0x00], [126, 126, 126]),
        ];
        for (name, raw, expected) in cases {
            assert_eq!(decode_tes4_hclr(raw), Some(expected), "NPC {name}");
        }
        // Padding byte raw[3] is ignored even if non-zero.
        assert_eq!(
            decode_tes4_hclr([159, 154, 151, 255]),
            Some([159, 154, 151])
        );
    }

    #[test]
    fn uriel_septim_oblivion_hair_tint_is_clamped_and_neutral() {
        let uriel = decode_tes4_hclr([0x9f, 0x9a, 0x97, 0x00]).unwrap();
        let srgb = hair_tint_rgb_srgb(uriel, true);
        let linear = hair_tint_rgb_linear(uriel, true);

        for c in srgb.into_iter().chain(linear) {
            assert!((0.0..=1.0).contains(&c), "channel out of [0,1]: {c}");
        }
        assert!(
            channel_spread(linear) < 0.05,
            "Uriel Septim linear hair tint spread too large: {linear:?}"
        );
        // Warm neutral gray: R >= G >= B (no teal shift).
        assert!(linear[0] >= linear[1] && linear[1] >= linear[2]);

        let tinted = apply_hair_texture_tint([0.8, 0.8, 0.8], uriel, true);
        for c in tinted {
            assert!((0.0..=1.0).contains(&c));
        }
        assert!(channel_spread(tinted) < 0.05);

        let exact_gray = apply_hair_texture_tint([0.5, 0.5, 0.5], [128, 128, 128], true);
        assert_eq!(exact_gray[0], exact_gray[1]);
        assert_eq!(exact_gray[1], exact_gray[2]);
    }

    #[test]
    fn legacy_fnv_hair_tint_mode_is_preserved_unchanged() {
        let uriel = [159, 154, 151];
        assert_eq!(hair_tint_mode(false), HairTintMode::FnvUnclampedLegacy);
        assert_eq!(hair_tint_mode(true), HairTintMode::OblivionClampedSrgb);

        let srgb = hair_tint_rgb_srgb(uriel, false);
        assert!((srgb[0] - (2.0 * 159.0 / 255.0)).abs() < 1e-6);
        assert!((srgb[1] - (2.0 * 154.0 / 255.0)).abs() < 1e-6);
        assert!((srgb[2] - (2.0 * 151.0 / 255.0)).abs() < 1e-6);
        assert!(srgb[0] > 1.0 && srgb[1] > 1.0 && srgb[2] > 1.0);

        let linear = hair_tint_rgb_linear(uriel, false);
        assert!(linear[0] > 1.0);
        let tex = [0.5, 0.4, 0.3];
        let legacy_out = apply_hair_texture_tint(tex, uriel, false);
        for ((out, t), l) in legacy_out.iter().zip(tex).zip(linear) {
            assert!((*out - t * l).abs() < 1e-6);
        }
    }

    #[test]
    fn srgb_to_linear_handles_threshold_and_invalid_values() {
        assert_eq!(srgb_to_linear(0.0), 0.0);
        assert_eq!(srgb_to_linear(-0.5), 0.0);
        assert_eq!(srgb_to_linear(f32::NAN), 0.0);
        assert_eq!(srgb_to_linear(f32::INFINITY), 0.0);
        assert!((srgb_to_linear(1.0) - 1.0).abs() < 1e-6);
        assert!((srgb_to_linear(0.04045) - 0.04045 / 12.92).abs() < 1e-7);
        assert!((srgb_to_linear(0.5) - ((0.5_f32 + 0.055) / 1.055).powf(2.4)).abs() < 1e-6);
    }

    #[test]
    fn decode_facegen_validates_lengths_and_sanitizes_non_finite() {
        let mut fggs_vals = vec![0.25_f32; OBLIVION_FGGS_COUNT];
        fggs_vals[3] = f32::NAN;
        fggs_vals[4] = f32::INFINITY;
        let fggs = bytes_from_f32s(&fggs_vals);
        let fgga = bytes_from_f32s(&[-0.5_f32; OBLIVION_FGGA_COUNT]);
        let fgts = bytes_from_f32s(&[0.125_f32; OBLIVION_FGTS_COUNT]);

        let decoded = decode_oblivion_facegen(Some(&fggs), Some(&fgga), Some(&fgts)).unwrap();
        assert_eq!(decoded.fggs.len(), OBLIVION_FGGS_COUNT);
        assert_eq!(decoded.fgga.len(), OBLIVION_FGGA_COUNT);
        assert_eq!(decoded.fgts.len(), OBLIVION_FGTS_COUNT);
        assert_eq!(decoded.fggs[0], 0.25);
        assert_eq!(decoded.fggs[3], 0.0);
        assert_eq!(decoded.fggs[4], 0.0);
        assert_eq!(decoded.fgga[0], -0.5);
        assert_eq!(decoded.fgts[0], 0.125);

        assert!(decode_oblivion_facegen(None, None, None).is_none());
        let partial = decode_oblivion_facegen(Some(&fggs), None, None).unwrap();
        assert_eq!(partial.fggs.len(), OBLIVION_FGGS_COUNT);
        assert!(partial.fgga.is_empty());
        assert!(partial.fgts.is_empty());

        // Malformed lengths rejected for every subrecord.
        assert!(decode_oblivion_facegen(Some(&fggs[..196]), Some(&fgga), Some(&fgts)).is_none());
        assert!(decode_oblivion_facegen(Some(&fggs), Some(&fgga[..116]), Some(&fgts)).is_none());
        assert!(decode_oblivion_facegen(Some(&fggs), Some(&fgga), Some(&fgts[..12])).is_none());
        assert!(decode_facegen_floats(&[], usize::MAX).is_none());
    }

    #[test]
    fn merge_oblivion_facegen_sums_pads_truncates_and_sanitizes() {
        let race = FaceGen {
            fggs: vec![1.0, f64::NAN, 0.5],
            fgga: vec![0.25; 40],
            fgts: vec![f64::MAX],
        };
        let npc = FaceGen {
            fggs: vec![0.5, 2.0],
            fgga: vec![0.75],
            fgts: vec![f64::MAX],
        };
        let merged = merge_oblivion_facegen(&race, &npc);
        assert_eq!(merged.fggs.len(), OBLIVION_FGGS_COUNT);
        assert_eq!(merged.fgga.len(), OBLIVION_FGGA_COUNT);
        assert_eq!(merged.fgts.len(), OBLIVION_FGTS_COUNT);
        assert_eq!(merged.fggs[0], 1.5);
        assert_eq!(merged.fggs[1], 2.0);
        assert_eq!(merged.fggs[2], 0.5);
        assert_eq!(merged.fggs[3], 0.0);
        assert_eq!(merged.fgga[0], 1.0);
        assert_eq!(merged.fgga[1], 0.25);
        assert_eq!(merged.fgts[0], 0.0); // Overflowing f64::MAX + f64::MAX sanitized.
    }

    #[test]
    fn apply_oblivion_facegen_and_skin_offset_guard_mismatches() {
        let egm = Egm {
            vertices: 2,
            symmetric: 1,
            asymmetric: 1,
            basis_version: 7,
            modes: vec![
                (0.5, vec![[2, 0, 0], [0, 4, 0]]),
                (0.25, vec![[0, 0, 8], [4, 0, 0]]),
            ],
        };
        let fg = FaceGen {
            fggs: vec![1.0, f64::NAN],
            fgga: vec![2.0],
            fgts: vec![1.0],
        };
        let base = [[0.0_f32; 3], [1.0, 1.0, 1.0]];
        assert_eq!(
            apply_oblivion_facegen_to_positions(&base, &egm, &fg),
            vec![[1.0, 0.0, 4.0], [3.0, 3.0, 1.0]]
        );

        // Mismatched vertex count returns unchanged copy.
        let wrong = [[0.0_f32; 3], [1.0, 1.0, 1.0], [9.0; 3]];
        assert_eq!(
            apply_oblivion_facegen_to_positions(&wrong, &egm, &fg),
            wrong.to_vec()
        );

        // Non-finite scale returns unchanged copy.
        let mut bad_egm = egm.clone();
        bad_egm.modes[0].0 = f32::NAN;
        assert_eq!(
            apply_oblivion_facegen_to_positions(&base, &bad_egm, &fg),
            base.to_vec()
        );

        let egt = Egt {
            rows: 1,
            columns: 2,
            symmetric: 1,
            asymmetric: 0,
            basis_version: 81,
            modes: vec![(2.0, [vec![10, -10], vec![0, 0], vec![5, 5]])],
        };
        assert_eq!(
            oblivion_skin_offset(&egt, &fg),
            Some(vec![[20.0, 0.0, 10.0], [-20.0, 0.0, 10.0]])
        );
        let empty_egt = Egt { rows: 0, ..egt };
        assert!(oblivion_skin_offset(&empty_egt, &fg).is_none());
    }

    #[test]
    fn has_neutral_facegen_checks_epsilon_and_finiteness() {
        assert!(has_neutral_facegen(&FaceGen::default()));
        assert!(has_neutral_facegen(&FaceGen {
            fggs: vec![0.0, -0.0, 5e-7],
            fgga: vec![-5e-7],
            fgts: vec![0.0],
        }));
        assert!(!has_neutral_facegen(&FaceGen {
            fggs: vec![1e-4],
            ..FaceGen::default()
        }));
        assert!(!has_neutral_facegen(&FaceGen {
            fgts: vec![f64::NAN],
            ..FaceGen::default()
        }));
    }

    #[test]
    fn lip_morph_resolution_gating_aliases_clamping_and_apply() {
        let bytes = tri_bytes(
            3,
            &[
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [1.0, 0.0, -1.0],
            ],
            &[
                ("Ee", 0.5, vec![[2, 0, 0], [0, 0, 0], [0, 0, 0]]),
                ("Aah", 1.0, vec![[0, 0, 0], [0, 2, 0], [0, 0, 0]]),
            ],
            &[("BlinkLeft", vec![1]), ("EyeSquintLeft", vec![])],
        );
        let tri = Tri::parse(&bytes).unwrap();

        let channels = [
            ("Eee", 0.6),
            ("Ee", 1.5), // Alias collision: keeps max clamped weight 1.0.
            ("SquintLeft", 0.4),
            ("BlinkLeft", 0.5),
            ("Aah", -0.2),
            ("Unknown", 0.9),
            ("Aah", f32::NAN),
        ];

        // Gated off when not Oblivion.
        assert!(resolve_lip_morphs_for_tri(&tri, &channels, false).is_empty());

        let resolved = resolve_lip_morphs_for_tri(&tri, &channels, true);
        assert_eq!(
            resolved,
            vec![
                ResolvedMorphTarget {
                    morph_name: "BlinkLeft".into(),
                    weight: 0.5,
                },
                ResolvedMorphTarget {
                    morph_name: "Ee".into(),
                    weight: 1.0,
                },
                ResolvedMorphTarget {
                    morph_name: "EyeSquintLeft".into(),
                    weight: 0.4,
                },
            ]
        );

        let moved = apply_lip_morphs_to_positions(&tri.positions[..3], &tri, &resolved);
        assert_eq!(moved, vec![[1.0, 0.0, 0.0], [1.0, 0.0, -0.5], [0.0, 1.0, 0.0]]);

        // Hand-constructed malformed modifier must not panic.
        let mut bad_tri = tri.clone();
        bad_tri.modifiers[0].first_target = 999;
        let safe = apply_lip_morphs_to_positions(&tri.positions[..3], &bad_tri, &resolved);
        assert_eq!(safe, vec![[1.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    }

    #[test]
    fn lip_path_for_voice_maps_audio_extensions_to_lowercase_lip() {
        assert_eq!(
            lip_path_for_voice(r"sound\voice\oblivion.esm\imperial\m\line_1.mp3"),
            r"sound\voice\oblivion.esm\imperial\m\line_1.lip"
        );
        assert_eq!(
            lip_path_for_voice(r"Sound\Voice\Oblivion.esm\Imperial\M\Line_1.MP3"),
            r"Sound\Voice\Oblivion.esm\Imperial\M\Line_1.lip"
        );
        assert_eq!(lip_path_for_voice("voice/a/line.WAV"), "voice/a/line.lip");
        assert_eq!(lip_path_for_voice("voice/a/line.OGG"), "voice/a/line.lip");
        assert_eq!(lip_path_for_voice("voice/a/line.LIP"), "voice/a/line.lip");
        assert_eq!(
            lip_path_for_voice(r"sound\voice\oblivion.esm\imperial\line_1"),
            r"sound\voice\oblivion.esm\imperial\line_1.lip"
        );
        assert_eq!(lip_path_for_voice(""), "");
    }
}
