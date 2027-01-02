//! Evidence for docs/spec-notes/voice.md §7 (issues #10438, #10439), counts and FormIDs only:
//!
//! - the lines bound to one actor base (INFO `ANAM`, or a `GetIsID` condition on the
//!   subject) whose Traits come from a template: is the response's file in the record's own
//!   voice folder, in the template's, in both or in neither;
//! - the creatures without a voice type, by creature type, and every super mutant's.
//!
//! cargo run --release -p fnv-voice --example voice_type_survey -- <Data> <plugin.esm>...

use fnv_esm::raw::{record_flags, visit_records};
use fnv_esm::{LoadOrder, Plugin};
use fnv_vfs::{Vfs, DEFAULT_ARCHIVE_LIST};
use fnv_voice::VoiceBank;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;

/// GetIsID [documented: xEdit wbCTDAFunctions, index 72].
const GET_IS_ID: u16 = 72;

/// CREA DATA's type of a super mutant [documented: xEdit wbCreatureTypeEnum: 0 animal,
/// 1 mutated animal, 2 mutated insect, 3 abomination, 4 super mutant, 5 feral ghoul,
/// 6 robot, 7 giant].
const SUPER_MUTANT: u8 = 4;

fn u32_at(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()))
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let dir = Path::new(&a[0]);
    let plugins: Vec<Plugin> = a[1..].iter().map(|n| Plugin::open(dir.join(n)).unwrap()).collect();
    let lo = LoadOrder::new(&plugins).unwrap();
    let names: Vec<&str> = a[1..].iter().map(String::as_str).collect();
    let vfs = Arc::new(Vfs::open(dir, &Vfs::archive_order(dir, &DEFAULT_ARCHIVE_LIST, &names)).unwrap());
    let bank = VoiceBank::build(&lo, vfs);
    let ix = &bank.index;

    let mut named: HashMap<u32, BTreeSet<u32>> = HashMap::new();
    let mut lists: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut edid: HashMap<u32, String> = HashMap::new();
    let mut female: HashMap<u32, bool> = HashMap::new();
    // CREA: DATA type byte, and the base of each placed ACRE.
    let mut creature_type: BTreeMap<u32, u8> = BTreeMap::new();
    let mut placed: HashMap<u32, u32> = HashMap::new();
    for (pi, p) in lo.plugins.iter().enumerate() {
        visit_records(p.nodes.get(1..).unwrap_or_default(), &mut |r, _| {
            if r.header.flags & record_flags::DELETED != 0 {
                return;
            }
            let sig = &r.header.sig;
            if !matches!(sig, b"INFO" | b"LVLN" | b"LVLC" | b"NPC_" | b"CREA" | b"ACRE") {
                return;
            }
            let (Some(id), Ok(subs)) = (lo.to_global(pi, r.header.form_id), r.subrecords()) else { return };
            if let Some(s) = subs.iter().find(|s| &s.sig == b"EDID") {
                edid.insert(id, fnv_util::text::decode(&s.data).trim_end_matches('\0').to_string());
            }
            match sig {
                b"INFO" => {
                    let mut to = BTreeSet::new();
                    to.extend(ix.lines.get(&id).and_then(|l| l.speaker));
                    for c in subs.iter().filter(|s| &s.sig == b"CTDA") {
                        // type at 0 (the comparison in its top three bits, 0 =), the value
                        // at 4, function at 8, parameter 1 at 12, run on at 20
                        // [documented: xEdit CTDA].
                        let d = &c.data;
                        let is = d[0] >> 5 == 0 && f32::from_bits(u32_at(d, 4)) == 1.0 && u32_at(d, 20) == 0;
                        if is && u16::from_le_bytes([d[8], d[9]]) == GET_IS_ID {
                            to.extend(lo.to_global(pi, u32_at(d, 12)));
                        }
                    }
                    named.insert(id, to);
                }
                b"LVLN" | b"LVLC" => {
                    // LVLO: the entry's form at 4 [documented: xEdit].
                    lists.insert(id, subs.iter().filter(|s| &s.sig == b"LVLO").filter_map(|s| lo.to_global(pi, u32_at(&s.data, 4))).collect());
                }
                b"ACRE" => {
                    if let Some(b) = subs.iter().find(|s| &s.sig == b"NAME").and_then(|s| lo.to_global(pi, u32_at(&s.data, 0))) {
                        *placed.entry(b).or_default() += 1;
                    }
                }
                _ => {
                    female.insert(id, subs.iter().find(|s| &s.sig == b"ACBS").is_some_and(|s| s.data[0] & 1 != 0));
                    if sig == b"CREA" {
                        creature_type.insert(id, subs.iter().find(|s| &s.sig == b"DATA").map_or(255, |s| s.data[0]));
                    }
                }
            }
        });
    }
    let name = |id: u32| edid.get(&id).cloned().unwrap_or_default();

    // Every actor whose traits `id` can show.
    fn sources(id: u32, ix: &fnv_voice::VoiceIndex, lists: &HashMap<u32, Vec<u32>>, seen: &mut BTreeSet<u32>, out: &mut BTreeSet<u32>) {
        if !seen.insert(id) {
            return;
        }
        match (lists.get(&id), ix.trait_templates.get(&id)) {
            (Some(l), _) => l.iter().for_each(|&e| sources(e, ix, lists, seen, out)),
            (None, Some(&t)) => sources(t, ix, lists, seen, out),
            _ => {
                out.insert(id);
            }
        }
    }
    let of = |id: u32| {
        let mut out = BTreeSet::new();
        sources(id, ix, &lists, &mut BTreeSet::new(), &mut out);
        out
    };

    let mut counts: BTreeMap<(&str, &str), (u32, BTreeSet<u32>)> = BTreeMap::new();
    let mut lines: Vec<u32> = named.keys().copied().collect();
    lines.sort_unstable();
    let mut show = Vec::new();
    for info in lines {
        let Some(line) = ix.lines.get(&info) else { continue };
        for &b in named[&info].iter().filter(|b| ix.trait_templates.contains_key(b)) {
            let own = ix.speakers.get(&b).copied();
            let src = of(b);
            let from: BTreeSet<Option<u32>> = src.iter().map(|s| ix.speakers.get(s).copied()).collect();
            let direct = if lists.contains_key(&ix.trait_templates[&b]) { "list" } else { "actor" };
            for k in 0..line.responses.len() {
                let has = |v: Option<u32>| v.is_some_and(|v| bank.file_for_voice(info, k, v).is_some());
                let kind = if from == BTreeSet::from([own]) {
                    "same voice either way"
                } else {
                    let theirs = from.iter().filter(|v| has(**v)).count();
                    match (has(own), theirs) {
                        (true, 0) => "own folder only",
                        (true, n) if n == from.len() => "own and every template voice",
                        (true, _) => "own and some template voices",
                        (false, 0) if bank.recorded(info, k) => "neither, another voice has it",
                        (false, 0) => "neither, never recorded",
                        (false, n) if n == from.len() => "every template voice, not own",
                        (false, _) => "some template voices, not own",
                    }
                };
                let e = counts.entry((direct, kind)).or_default();
                e.0 += 1;
                e.1.insert(b);
                if kind != "same voice either way" {
                    let how = if line.speaker == Some(b) { "ANAM" } else { "GetIsID" };
                    let sex = src.iter().filter(|s| female.get(s) != female.get(&b)).count();
                    show.push(format!("{kind}\t{direct}\t{info:08X}\t{b:08X} {}\t{how}\t{} of {} sources of the other sex", name(b), sex, src.len()));
                }
            }
        }
    }
    println!("== responses of lines bound to an actor whose Traits come from a template");
    for ((d, k), (n, who)) in &counts {
        println!("  {d:<5} {k:<34} {n:>5} responses, {:>4} actors", who.len());
    }
    show.sort();
    show.iter().for_each(|s| println!("{s}"));

    println!("== creatures without a voice type (after their templates), by creature type: records, with a voice, placed without");
    let mut by: BTreeMap<u8, (u32, u32, u32)> = BTreeMap::new();
    for (&id, &ty) in &creature_type {
        let e = by.entry(ty).or_default();
        e.0 += 1;
        if of(id).iter().any(|s| ix.speakers.contains_key(s)) {
            e.1 += 1;
        } else {
            e.2 += placed.get(&id).copied().unwrap_or(0);
        }
    }
    println!("  {by:?}");
    for (&id, _) in creature_type.iter().filter(|(_, t)| **t == SUPER_MUTANT) {
        let v: BTreeSet<String> = of(id).iter().map(|s| ix.speakers.get(s).and_then(|v| ix.voice_types.get(v)).cloned().unwrap_or("-".into())).collect();
        println!("  super mutant {id:08X} {} template {} placed {} voice {v:?}", name(id), ix.trait_templates.contains_key(&id), placed.get(&id).copied().unwrap_or(0));
    }
}
