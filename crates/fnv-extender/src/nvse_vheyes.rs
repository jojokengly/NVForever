//! vheyes-nvse's functions (#1016): the moon's look (SetMoon…, GetMoonDoomState,
//! GetMoonAngle), the reference 3D refresh helpers (QueueRefClone, StampRef,
//! DeferRefUpdate3D, DetachRef3D, QueueRef3D …), the queued console command and Stewie's
//! Tweaks' stored ammunition [documented: each page in the wiki export;
//! docs/spec-notes/ext-vheyes.md; observed: `vheyes-nvse.dll` 2.2 (22) with
//! `jip_nvse.dll` 57.30 (5730) on Fallout: New Vegas 1.4.0.525 (`040020D0`) +
//! xNVSE 6.4.9 with the 10 canonical base masters].
//!
//! NVForever tracks pending VHeyes `QueueRef3D` clone requests in `vheyes.clone_queue`
//! alongside `vheyes.rebuild`, which the renderer drains via [`Game::take_rebuild_3d`]
//! (`nvf-play` `script_draw::collect_refreshes`). `GetRefCloneQueueCount` and
//! `IsRefMidClone` report `vheyes.clone_queue` (leaving ordinary `Update3D` refreshes
//! separate), and `DetachRef3D` / `DeferRefUpdate3D` refuse mid-clone references
//! [observed: `tools/capture/nvse/catalogs/vheyes_clone_queue_20261229.json`,
//! `vh_cq_01_queue_and_midclone`]. The moon's look is kept for the engine
//! ([`Game::moon_look`]); the engine's sky does not read it yet (follow-up,
//! ext-vheyes.md §3).

use crate::traits::*;
use fnv_game::game::{Game, RunCtx};
use fnv_script::vm::XVal;
use fnv_sim::FormId;
// This module's state in `Game` is defined in `fnv_game::ext_state` (#9648).
pub use fnv_game::ext_state::nvse_vheyes::{MoonFade, MoonLook, VheyesState};

fn num(args: &[XVal], k: usize, dflt: f64) -> f64 {
    match args.get(k) {
        Some(XVal::Num(x)) => *x,
        _ => dflt,
    }
}

fn yes(b: bool) -> XVal {
    XVal::Num(f64::from(u8::from(b)))
}

/// The most references DeferRefUpdate3D keeps waiting [hypothesis: the page names "full
/// list" without its size].
pub const DEFER_LIMIT: usize = 4096;

/// The most requests a queue the engine takes ([`Game::take_rebuild_3d`],
/// `take_clamp_requests`, `take_allow_attack`) holds: a reference asked twice before
/// the engine takes the queue is in it once, and past the limit the oldest goes, so a
/// script asking every frame cannot grow it while nothing takes it [decision, ext-vheyes.md §3].
pub const QUEUE_LIMIT: usize = 1024;

/// Put `r` in an engine queue once, keeping it under [`QUEUE_LIMIT`].
pub(crate) fn queue_once(q: &mut Vec<FormId>, r: FormId) {
    if q.contains(&r) {
        return;
    }
    if q.len() >= QUEUE_LIMIT {
        q.remove(0);
    }
    q.push(r);
}

/// What this module adds to `Game`.
pub trait NvseVheyesGame {
    fn moon_look(&self, days: f64) -> (MoonLook, Option<f64>, f64);
    fn set_moon_angle(&mut self, angle: f64);
    fn take_rebuild_3d(&mut self) -> Vec<FormId>;
}

impl NvseVheyesGame for Game<'_> {
    /// The moon's look for the engine's sky: the flags, the scale (SetMoonScale, else
    /// SetMoonGrowth's for `days` game days passed), and the cross-fade's alpha now (1
    /// when none).
    fn moon_look(&self, days: f64) -> (MoonLook, Option<f64>, f64) {
        let m = self.vheyes.moon;
        // [documented: SetMoonGrowth, "base * perDay ^ (GetGameDaysPassed - anchorDay),
        // clamped to max and never below the anchor"].
        let grown = m.growth.map(|(base, per, max, anchor)| (base * per.powf(days - anchor)).min(max).max(base));
        let alpha = m.fade.map_or(1.0, |f| {
            let half = f.duration / 2.0;
            let el = self.time_real() - f.start;
            if half <= 0.0 { 1.0 } else { ((el - half).abs() / half).clamp(0.0, 1.0) }
        });
        (m, m.scale.or(grown), alpha)
    }

    /// The engine's sky tells the moon's angle (90 overhead).
    fn set_moon_angle(&mut self, angle: f64) {
        self.vheyes.moon_angle = angle;
    }

    /// The engine takes the references whose 3D is to be built again, settling any
    /// pending VHeyes `QueueRef3D` clone-queue entries at the same handoff.
    fn take_rebuild_3d(&mut self) -> Vec<FormId> {
        self.vheyes.clone_queue.clear();
        std::mem::take(&mut self.vheyes.rebuild)
    }
}

/// The `Game` methods of this module that only this crate uses.
pub(crate) trait NvseVheyesOwn {
    fn moon_fade_step(&mut self);
    fn vheyes_tick(&mut self);
}

impl NvseVheyesOwn for Game<'_> {
    /// The moon's fade for the time now: the looks change at the midpoint, the fade ends
    /// after its duration.
    fn moon_fade_step(&mut self) {
        let now = self.time_real();
        if let Some(mut f) = self.vheyes.moon.fade {
            if !f.applied && now - f.start >= f.duration / 2.0 {
                (self.vheyes.moon.doom_set, self.vheyes.moon.doom, self.vheyes.moon.full) = f.to;
                f.applied = true;
            }
            self.vheyes.moon.fade = (now - f.start < f.duration).then_some(f);
        }
    }

    /// The per-frame part: the moon's fade, DeferRefUpdate3D's flush and the queued
    /// console command. Called from [`Game::tick`].
    fn vheyes_tick(&mut self) {
        self.moon_fade_step();
        // DeferRefUpdate3D holds any entry whose reference is currently mid-clone in
        // `clone_queue` and flushes non-mid-clone entries into `rebuild` (and stamps
        // when requested) [documented: DeferRefUpdate3D; "dropped/invalid entries are
        // never stamped"; design: documented vheyes-nvse waits until the whole clone
        // queue settles (`GetRefCloneQueueCount == 0`) before processing waiting
        // references, whereas NVForever has no clone thread to race with and gates
        // per-reference on `clone_queue` so unrelated references and ordinary
        // `Update3D` traffic proceed].
        let pending = std::mem::take(&mut self.vheyes.deferred);
        for (r, stamp) in pending {
            if self.vheyes.clone_queue.contains(&r) {
                self.vheyes.deferred.push((r, stamp));
                continue;
            }
            if fnv_game::functions::base_of(self, r).is_none() {
                continue;
            }
            queue_once(&mut self.vheyes.rebuild, r);
            if stamp {
                if let Some(m) = fnv_game::nif_blocks::model_of(self, r) {
                    self.vheyes.stamps.insert(r, m.to_ascii_lowercase());
                }
            }
        }
        if self.vheyes.armed.is_some_and(|f| self.frame >= f) {
            self.vheyes.armed = None;
            let text = self.mod_files.read_text("Config\\vheyes-nvse\\QueuedCommand.txt").unwrap_or_default();
            for line in text.lines().map(str::trim).filter(|l| !l.is_empty()).take(8) {
                crate::nvse_console::call(self, "console", None, &[XVal::Str(line.to_string())]);
            }
        }
    }
}

/// The functions of this file; `None` for any other name.
pub(crate) fn call(g: &mut Game, _ctx: &RunCtx, name: &str, subject: Option<FormId>, args: &[XVal]) -> Option<Result<XVal, String>> {
    let zero = XVal::Num(0.0);
    // A reference the 3D functions act on: not the player, and placed [documented: their
    // "0 = player/invalid"].
    let valid = |g: &Game, r: Option<FormId>| r.filter(|&r| r != FormId::PLAYER_REF && fnv_game::functions::base_of(g, r).is_some());
    let v = match name {
        // ---- the moon (void) [documented: each page] ----
        "setmoondoom" => {
            g.vheyes.moon.doom = num(args, 0, 0.0) != 0.0;
            zero
        }
        "setmoondoomset" => {
            g.vheyes.moon.doom_set = num(args, 0, 0.0) != 0.0;
            zero
        }
        "setmoonfull" => {
            g.vheyes.moon.full = num(args, 0, 0.0) != 0.0;
            zero
        }
        // Above 0 a multiplier; 0 or below hands the size back [documented].
        "setmoonscale" => {
            let s = num(args, 0, 0.0);
            g.vheyes.moon.scale = (s > 0.0).then_some(s);
            zero
        }
        "setmoongrowth" => {
            g.vheyes.moon.growth = Some((num(args, 0, 1.0), num(args, 1, 1.0), num(args, 2, 1.0), num(args, 3, 0.0)));
            zero
        }
        "setmoonshadowmult" => {
            g.vheyes.moon.shadow = (num(args, 0, 1.0), num(args, 1, 0.0) != 0.0);
            zero
        }
        // `duration doomSet doomTex full`: the looks change at the invisible midpoint; a
        // call while one runs is ignored [documented: SetMoonFade].
        "setmoonfade" => {
            if g.vheyes.moon.fade.is_none() {
                let now = g.time_real();
                let to = (num(args, 1, 0.0) != 0.0, num(args, 2, 0.0) != 0.0, num(args, 3, 0.0) != 0.0);
                let duration = num(args, 0, 0.0).max(0.0);
                g.vheyes.moon.fade = Some(MoonFade { start: now, duration, to, applied: false });
                // A zero fade changes the looks at once; only the fade's step runs, not
                // the frame's flush or queued console lines.
                if duration == 0.0 {
                    g.moon_fade_step();
                }
            }
            zero
        }
        // 2 forced-full doom moon, 1 the doom set, 0 vanilla [documented].
        "getmoondoomstate" => XVal::Num(if g.vheyes.moon.doom {
            2.0
        } else if g.vheyes.moon.doom_set {
            1.0
        } else {
            0.0
        }),
        // [documented: GetMoonAngle, "Returns 0 if there is no sky/moon"]: what the
        // engine's sky told, 0 before it tells (follow-up: it does not tell yet).
        "getmoonangle" => XVal::Num(g.vheyes.moon_angle),
        // ---- the 3D refresh helpers ----
        // Pending VHeyes `QueueRef3D` clone-queue count and per-reference mid-clone check
        // (kept separate from ordinary `Update3D` refreshes)
        // [observed: `vheyes_clone_queue_20261229.json`, `vh_cq_01_queue_and_midclone`].
        "getrefclonequeuecount" => XVal::Num(g.vheyes.clone_queue.len() as f64),
        "isrefmidclone" => yes(subject.is_some_and(|r| g.vheyes.clone_queue.contains(&r))),
        // The 3D torn down [documented: DetachRef3D]: the scene mirror forgets it.
        // Refused (0) while the reference is mid-clone [observed: `vh_cq_01_queue_and_midclone`].
        "detachref3d" => match valid(g, subject) {
            Some(r) if !g.vheyes.clone_queue.contains(&r) => {
                g.scene.forget(r);
                XVal::Num(1.0)
            }
            _ => zero,
        },
        // [documented: QueueRef3D, "Queues the calling reference for background 3D
        // rebuild"]. Deduplicates while queued [observed: `vh_cq_01_queue_and_midclone`].
        "queueref3d" => match valid(g, subject) {
            Some(r) => {
                queue_once(&mut g.vheyes.rebuild, r);
                queue_once(&mut g.vheyes.clone_queue, r);
                XVal::Num(1.0)
            }
            None => zero,
        },
        // `[stampFlag]`: waits for the settled clone queue (`clone_queue` drained);
        // refused (0) while the reference is mid-clone [documented; observed:
        // `vh_cq_01_queue_and_midclone`].
        "deferrefupdate3d" => match valid(g, subject) {
            Some(r)
                if !g.vheyes.clone_queue.contains(&r)
                    && (g.vheyes.deferred.len() < DEFER_LIMIT || g.vheyes.deferred.iter().any(|(d, _)| *d == r)) =>
            {
                let stamp = num(args, 0, 0.0) != 0.0;
                g.vheyes.deferred.retain(|(d, _)| *d != r);
                g.vheyes.deferred.push((r, stamp));
                XVal::Num(1.0)
            }
            _ => zero,
        },
        // 1 when stamped, 0 when the base has no model path [documented: StampRef].
        "stampref" => {
            let m = subject.and_then(|r| fnv_game::nif_blocks::model_of(g, r).map(|m| (r, m)));
            match m {
                Some((r, m)) => {
                    g.vheyes.stamps.insert(r, m.to_ascii_lowercase());
                    XVal::Num(1.0)
                }
                None => zero,
            }
        }
        // A stamp that matches: 0; one that does not: 1; none yet: stamped and 0
        // (QueueRefCloneHard: 1, not stamped) [documented: QueueRefClone;
        // QueueRefCloneHard]. A reference without a model path: 0 [hypothesis].
        "queuerefclone" | "queuerefclonehard" => {
            let Some((r, m)) = subject.and_then(|r| fnv_game::nif_blocks::model_of(g, r).map(|m| (r, m.to_ascii_lowercase()))) else { return Some(Ok(zero)) };
            match g.vheyes.stamps.get(&r) {
                Some(s) => yes(*s != m),
                None if name == "queuerefclonehard" => XVal::Num(1.0),
                None => {
                    g.vheyes.stamps.insert(r, m);
                    zero
                }
            }
        }
        // Every stamp and the deferred list wiped; always 1 [documented].
        "clearrefstamps" => {
            g.vheyes.stamps.clear();
            g.vheyes.deferred.clear();
            XVal::Num(1.0)
        }
        // `[delayTicks]` (2): Data\Config\vheyes-nvse\QueuedCommand.txt's lines (up to 8)
        // run as console lines that many frames later, once; 1 armed [documented:
        // ArmQueuedConsoleCommand; the file is read when the lines run, from NVForever's
        // layer first (`fnv_game::mod_files`)].
        "armqueuedconsolecommand" => {
            let delay = num(args, 0, 2.0).max(0.0) as u64;
            g.vheyes.armed = Some(g.frame + delay);
            XVal::Num(1.0)
        }
        // Stewie's Tweaks `bRememberWeaponAmmos` (+ `[Remember Weapon Ammos]
        // bIncludeCount` for counts) stored clip rounds and ammo form on a player weapon
        // inventory reference [observed: 2026-12-29,
        // `tools/capture/nvse/catalogs/vheyes_stored_ammo_20261229.json`,
        // `vh_sa_01_stored_ammo_lifecycle`; documented: GECK wiki `GetStoredAmmoRounds`
        // requires both `bRememberWeaponAmmos` and `bIncludeCount`]. Returns -1 / 0 when
        // disabled, non-player, non-inventory, or no engine-published data exists for that
        // weapon.
        "getstoredammorounds" | "getstoredclip" => {
            let rounds = subject
                .and_then(|r| g.temp_item(r))
                .filter(|&(owner, _)| {
                    owner == FormId::PLAYER_REF
                        && g.remember_weapon_ammos_enabled()
                        && g.remember_weapon_ammo_count_enabled()
                })
                .and_then(|(_, item)| g.stored_ammo_rounds_of(item));
            XVal::Num(f64::from(rounds.unwrap_or(-1)))
        }
        "getstoredammotype" | "getstoredammoform" | "getstoredammo" => {
            let ammo = subject
                .and_then(|r| g.temp_item(r))
                .filter(|&(owner, _)| owner == FormId::PLAYER_REF && g.remember_weapon_ammos_enabled())
                .and_then(|(_, item)| g.stored_ammo_type_of(item).map(|ammo| ammo.0));
            XVal::Ref(ammo.unwrap_or(0))
        }
        _ => return None,
    };
    Some(Ok(v))
}
