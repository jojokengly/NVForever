//! The clips actors get up from the ground with (docs/spec-notes/unconscious.md §1 and §4):
//! found by name in the skeleton's `idleanims` folder, and chosen by how the body lies.
//!
//! - **Up and down** ([`Lie::Front`]): people, ghouls, protectrons …, one clip for lying
//!   on the back and one for lying on the front [observed: the `_male` IDLE records
//!   GetUpFaceUp and GetUpFaceDown ask IsFacingUp].
//! - **Left and right** ([`Lie::Side`]): the four-legged and the insects. Which side is up
//!   at the start of each clip is measured from its first pose on the skeleton, the same way
//!   as the body on the ground ([`left_side_up`]), and not taken from its name: whether
//!   "left" names the side that is up or the one it lies on is not documented [design].
//!   Where the first poses do not tell the two apart, the "right" clip is taken for lying
//!   face up [hypothesis].
//! - **One clip** for both: robots, flying insects, the gecko and the bighorner.

use crate::knockouts::{left_side_up, side_pairs};
use bevy::math::Affine3A;
use bevy::prelude::*;
use nvf_assets::actor::{bind_clip, ClipSource, PreparedSkeleton};
use nvf_assets::anim_play::{BlendPlayer, BoundClip, Layer};
use std::sync::Arc;

/// What tells a folder's two clips apart.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Lie {
    /// The first is for lying face up, the second for lying face down.
    #[default]
    Front,
    /// The first is for lying with the left side up, the second with the right side up.
    Side,
}

/// A get-up clip and its file (VFS path), for the log.
#[derive(Clone, Debug)]
pub struct GetUp {
    pub bound: Arc<BoundClip>,
    pub path: String,
}

/// The get-up clips of a skeleton.
#[derive(Clone, Debug, Default)]
pub struct GetUps {
    pub by: Lie,
    pub clips: [Option<GetUp>; 2],
}

/// Names under `idleanims\`, the first pair that a folder has whole, else the first that it
/// has one of [observed: the file names in the creature folders of `Fallout - Meshes.bsa`;
/// the centaur's have a space in them; the add-ons' own archives were not looked through].
const FRONT: [[&str; 2]; 3] = [
    ["mt_knockdownfaceup", "mt_knockdownfacedown"],
    ["specialidle_getupfaceup", "specialidle_getupfacedown"],
    ["mtspecialidle_knockdownfaceup", "mtspecialidle_knockdownfacedown"],
];
/// Right, then left.
const SIDES: [[&str; 2]; 5] = [
    ["mtspecialidle_getupright", "mtspecialidle_getupleft"],
    ["mtspecialidle_knockdownfaceright", "mtspecialidle_knockdownfaceleft"],
    ["specialidle_getupright", "specialidle_getupleft"],
    ["specialidle_ getupright", "specialidle_ getupleft"],
    ["getupright", "getupleft"],
];
const SINGLE: [&str; 3] = ["specialidle_getup", "specialidle_knockdowngetup", "getup"];

/// The clips of `folder` (the skeleton's), `load` giving one by its path when it is there:
/// up and down, or (`Lie::Side`) right and left; a single one stands first, alone.
fn find<T>(folder: &str, mut load: impl FnMut(&str) -> Option<T>) -> (Lie, [Option<(T, String)>; 2]) {
    let mut get = |name: &str| {
        let path = format!("{folder}\\idleanims\\{name}.kf");
        load(&path).map(|c| (c, path))
    };
    let mut part = None;
    for (by, names) in FRONT.iter().map(|n| (Lie::Front, n)).chain(SIDES.iter().map(|n| (Lie::Side, n))) {
        match names.map(&mut get) {
            [None, None] => {}
            whole @ [Some(_), Some(_)] => return (by, whole),
            one => part = part.or(Some((by, one))),
        }
    }
    part.unwrap_or_else(|| (Lie::Front, [SINGLE.iter().find_map(|n| get(n)), None]))
}

impl GetUps {
    /// The get-up clips in `folder` (the skeleton's), bound to `skel`.
    pub fn load(ctx: &mut impl ClipSource, folder: &str, skel: &PreparedSkeleton) -> GetUps {
        let (by, found) = find(folder, |path| ctx.data().vfs.exists(path).then(|| ctx.clip(path)).flatten().map(|c| Arc::new(bind_clip(skel, c))));
        let clips = found.map(|c| c.map(|(bound, path)| GetUp { bound, path }));
        if by == Lie::Front {
            return GetUps { by, clips };
        }
        GetUps::by_side(clips, |c| left_up_at_start(skel, c))
    }

    /// A right and a left clip, in the order of the side that `left_up` finds up in each.
    fn by_side(clips: [Option<GetUp>; 2], left_up: impl Fn(&Arc<BoundClip>) -> Option<bool>) -> GetUps {
        let [right, left] = &clips;
        let up = |c: &Option<GetUp>| c.as_ref().and_then(|c| left_up(&c.bound));
        match (up(right), up(left)) {
            (Some(false), Some(true)) => {
                let [right, left] = clips;
                GetUps { by: Lie::Side, clips: [left, right] }
            }
            (Some(true), Some(false)) => GetUps { by: Lie::Side, clips },
            _ => GetUps { by: Lie::Front, clips },
        }
    }

    /// The clip for a body that lies face up or not, its left side up or not (`None`: not
    /// known, taken for up); the other one when that one is missing.
    pub fn pick(&self, face_up: Option<bool>, left_up: Option<bool>) -> Option<&GetUp> {
        let up = if self.by == Lie::Front { face_up } else { left_up };
        let k = usize::from(up == Some(false));
        self.clips[k].as_ref().or(self.clips[1 - k].as_ref())
    }
}

/// Whether the left side is up in the first pose of `clip` on `skel`.
fn left_up_at_start(skel: &PreparedSkeleton, clip: &Arc<BoundClip>) -> Option<bool> {
    let pose = first_pose(skel, clip);
    let at = |n: &String| skel.by_name.get(n).and_then(|&i| pose.get(i)).map(|a| Vec3::from(a.translation));
    let points: Vec<(Vec3, Vec3)> = side_pairs(skel.by_name.keys().map(String::as_str)).iter().filter_map(|(l, r)| Some((at(l)?, at(r)?))).collect();
    left_side_up(&points)
}

/// The nodes of `skel` in the first pose of `clip`, relative to the root (game space).
fn first_pose(skel: &PreparedSkeleton, clip: &Arc<BoundClip>) -> Vec<Affine3A> {
    let mut locals = skel.locals.clone();
    let mut player = BlendPlayer::new(vec![Entity::PLACEHOLDER; locals.len()], Arc::new(locals.clone()));
    player.layers[0] = Some(Layer { clip: clip.clone(), phase: 0.0, weight: 1.0 });
    let mut out = Vec::new();
    player.sample(&mut out);
    for (i, t) in out {
        if let Some(l) = locals.get_mut(i) {
            *l = t;
        }
    }
    (0..locals.len())
        .map(|i| {
            let (mut at, mut up) = (locals[i].compute_affine(), skel.parents.get(i).copied().flatten());
            // A skeleton has no more ancestors than nodes.
            for _ in 0..locals.len() {
                let Some(p) = up else { break };
                at = locals[p].compute_affine() * at;
                up = skel.parents.get(p).copied().flatten();
            }
            at
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_nif::anim::{Channel, TransformTrack};
    use nvf_assets::anim_play::Clip;

    /// The creature folders with a get-up clip and its names [observed: the listing of
    /// `Fallout - Meshes.bsa`, #10474 and unconscious.md §1], up or right first.
    const FOLDERS: &[(&str, Lie, &[&str])] = &[
        ("ghoul", Lie::Front, &["specialidle_getupfaceup", "specialidle_getupfacedown"]),
        ("protectron", Lie::Front, &["mtspecialidle_knockdownfaceup", "mtspecialidle_knockdownfacedown"]),
        ("dog", Lie::Side, &["mtspecialidle_getupright", "mtspecialidle_getupleft"]),
        ("radscorpion", Lie::Side, &["mtspecialidle_knockdownfaceright", "mtspecialidle_knockdownfaceleft"]),
        ("giantant", Lie::Side, &["mtspecialidle_knockdownfaceright", "mtspecialidle_knockdownfaceleft"]),
        ("nvmantis", Lie::Side, &["mtspecialidle_knockdownfaceright", "mtspecialidle_knockdownfaceleft", "specialidle_getup"]),
        ("sentrybot", Lie::Side, &["specialidle_getupright", "specialidle_getupleft"]),
        ("centaur", Lie::Side, &["specialidle_ getupright", "specialidle_ getupleft"]),
        ("molerat", Lie::Side, &["getupright", "getupleft"]),
        ("nvgiantrat", Lie::Side, &["getupright", "getupleft"]),
        ("nvgecko", Lie::Front, &["getup"]),
        ("nvbighorner", Lie::Front, &["getup"]),
        ("radroach", Lie::Front, &["specialidle_getup"]),
        ("blowfly", Lie::Front, &["specialidle_getup"]),
        ("eyebot", Lie::Front, &["specialidle_getup"]),
        ("queenant", Lie::Front, &["specialidle_getup"]),
        ("mistergutsy", Lie::Front, &["specialidle_knockdowngetup"]),
        ("robobrain", Lie::Front, &["specialidle_knockdowngetup"]),
    ];

    fn found(folder: &str, files: &[String]) -> (Lie, [Option<String>; 2]) {
        let (by, clips) = find(folder, |p| files.iter().any(|f| f == p).then_some(()));
        (by, clips.map(|c| c.map(|(_, path)| path)))
    }

    #[test]
    fn every_creature_folder_finds_its_own_clips() {
        for (name, by, files) in FOLDERS {
            let folder = format!("meshes\\creatures\\{name}");
            let files: Vec<String> = files.iter().map(|f| format!("{folder}\\idleanims\\{f}.kf")).collect();
            assert_eq!(found(&folder, &files), (*by, [files.first().cloned(), files.get(1).cloned()]), "{name}");
        }
        assert_eq!(found("meshes\\creatures\\none", &[]), (Lie::Front, [None, None]));
        // One of a pair alone still serves, a whole pair goes before it.
        let one = "f\\idleanims\\specialidle_getupfacedown.kf".to_string();
        assert_eq!(found("f", std::slice::from_ref(&one)), (Lie::Front, [None, Some(one.clone())]));
        let pair = ["f\\idleanims\\getupright.kf".to_string(), "f\\idleanims\\getupleft.kf".to_string()];
        assert_eq!(found("f", &[one, pair[0].clone(), pair[1].clone()]), (Lie::Side, pair.map(Some)));
    }

    /// With the game's data (`NVF_DATA=<Data>`): no creature folder has a clip named as a
    /// get-up without one being found.
    #[test]
    #[ignore = "needs the game's Data folder in NVF_DATA"]
    fn every_folder_on_disk_with_a_get_up_clip_finds_one() {
        let dir = std::path::PathBuf::from(std::env::var_os("NVF_DATA").expect("NVF_DATA"));
        let vfs = fnv_vfs::Vfs::open_default(&dir).unwrap();
        let named = |f: &str| f.contains("getup") || f.contains("knockdownface") || f.contains("knockdownget");
        let files = vfs.paths(|p| p.starts_with("meshes\\creatures\\") && p.ends_with(".kf") && p.rsplit_once("\\idleanims\\").is_some_and(|(_, f)| !f.contains('\\') && named(f)));
        assert!(!files.is_empty());
        let mut lost = Vec::new();
        for f in &files {
            let folder = f.rsplit_once("\\idleanims\\").unwrap().0;
            let (by, clips) = found(folder, &files);
            eprintln!("{f}: {folder} takes {by:?} {clips:?}");
            if clips == [None, None] {
                lost.push(f);
            }
        }
        assert!(lost.is_empty(), "no get-up clip found by name: {lost:#?}");
    }

    fn turned(roll: f32) -> Arc<TransformTrack> {
        let q = Quat::from_rotation_y(roll);
        Arc::new(TransformTrack { translation: Channel::Static(None), rotation: Channel::Static(Some([q.w, q.x, q.y, q.z])), euler: None, scale: Channel::Static(None), per_cycle: None })
    }

    /// A body whose legs stick out to its left (-x) and right, and a clip that starts with
    /// the body rolled by `roll` about its length (y).
    fn lying(roll: f32) -> (PreparedSkeleton, Arc<BoundClip>) {
        let names = ["Root", "Bip01 Pelvis", "Bip01 L Thigh", "Bip01 R Thigh"];
        let skel = PreparedSkeleton {
            names: names.map(|n| Some(n.to_string())).to_vec(),
            parents: vec![None, Some(0), Some(1), Some(1)],
            locals: vec![Transform::IDENTITY, Transform::from_xyz(0.0, 0.0, 30.0), Transform::from_xyz(-10.0, 0.0, 0.0), Transform::from_xyz(10.0, 0.0, 0.0)],
            by_name: names.iter().enumerate().map(|(i, n)| (n.to_string(), i)).collect(),
            ..default()
        };
        let mut clip: Clip = (*crate::ragdoll::tests::clip().clip).clone();
        clip.tracks = vec![("Bip01 Pelvis".into(), turned(roll))];
        clip.priorities = vec![30];
        let bound = Arc::new(bind_clip(&skel, Arc::new(clip)));
        (skel, bound)
    }

    #[test]
    fn a_side_clip_serves_the_side_its_first_pose_shows_up() {
        use std::f32::consts::FRAC_PI_2;
        let (skel, left_up) = lying(FRAC_PI_2);
        let (_, right_up) = lying(-FRAC_PI_2);
        assert_eq!((left_up_at_start(&skel, &left_up), left_up_at_start(&skel, &right_up)), (Some(true), Some(false)));
        let up = |bound: &Arc<BoundClip>, path: &str| Some(GetUp { bound: bound.clone(), path: path.into() });
        let measure = |c: &Arc<BoundClip>| left_up_at_start(&skel, c);
        // Whichever way round the names are.
        for (right, left) in [(&left_up, &right_up), (&right_up, &left_up)] {
            let g = GetUps::by_side([up(right, "right"), up(left, "left")], measure);
            for face_up in [None, Some(true), Some(false)] {
                assert!(Arc::ptr_eq(&g.pick(face_up, Some(true)).unwrap().bound, &left_up));
                assert!(Arc::ptr_eq(&g.pick(face_up, Some(false)).unwrap().bound, &right_up));
            }
        }
        // Not told apart by their poses: the right one for face up, as before.
        let g = GetUps::by_side([up(&left_up, "right"), up(&left_up, "left")], measure);
        assert_eq!(g.pick(Some(true), Some(false)).unwrap().path, "right");
        assert_eq!(g.pick(Some(false), Some(true)).unwrap().path, "left");
    }

    #[test]
    fn a_single_clip_serves_both_sides() {
        let (_, clip) = lying(0.0);
        let g = GetUps { by: Lie::Front, clips: [Some(GetUp { bound: clip, path: "getup".into() }), None] };
        assert!(g.pick(Some(true), None).is_some() && g.pick(Some(false), None).is_some());
        assert!(GetUps::default().pick(None, None).is_none());
    }
}
