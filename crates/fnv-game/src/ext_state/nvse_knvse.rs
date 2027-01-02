//! The state `nvse_knvse` keeps in `Game`: plain data, apart from the functions that
//! work on it (#9648).

use crate::game::Game;
use fnv_sim::FormId;
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};

/// What scripts asked of the actors' animations this session (second slice).
#[derive(Debug, Default)]
pub struct KnvseState {
    /// When the game first knew each actor's animations (game seconds).
    pub clock_start: HashMap<FormId, f64>,
    /// Menu seconds owned by the player's first-person device animations (pipboy.md §2).
    pub first_person_menu_seconds: f64,
    pub first_person_menu_start: Option<f64>,
    /// SetGlobalAnimTime: (actor, first person) -> (the value, that view's clock at the set).
    pub global: HashMap<(FormId, bool), (f64, f64)>,
    /// SetAnimCurrentTime's offsets and SetAnimWeight's weights, by (actor, path).
    pub offsets: HashMap<(FormId, String), f64>,
    pub weights: HashMap<(FormId, String), f64>,
    /// SetAnimAdditive: (actor, path) -> (first person, reference pose, its time).
    pub additive: HashMap<(FormId, String), (bool, String, f64)>,
    /// Per-view additive pose config so first- and third-person sequences of the same
    /// path do not overwrite each other [design].
    pub additive_views: HashMap<(FormId, bool, String), (String, f64)>,
    /// Text keys scripts gave a sequence: for every actor (`None`: AddAnimTextKey, or
    /// SetAnimTextKeys before a game is loaded) or one actor's.
    pub text_keys: HashMap<(Option<FormId>, String), TextKeys>,
    /// AddAnimTextKey's keys, for every actor, beside the file's or the ones above.
    pub added_text_keys: HashMap<String, TextKeys>,
    /// A new number each time a script changes text keys (0: none did), for the engine.
    pub text_key_changes: u64,
    /// SetAnimCurrentTime's and SetAnimWeight's calls for clips no script started, for the
    /// engine to take ([`KnvseState::ask_clip`]).
    pub clip_asks: Vec<ClipAsk>,
    /// The engine's reading of the sequence files ([`Game::set_sequence_info`]).
    pub sequences: HashMap<String, SequenceInfo>,
    /// AllowAttack calls, for the engine to take.
    pub allow_attack: Vec<FormId>,
    /// SetAnimCurrentTime calls waiting for the next frame: (actor, path, time).
    pub pending_times: Vec<(FormId, String, f64)>,
    pub pending_sequence_times: Vec<(FormId, bool, String, f64)>,
    pub pipboy_sequence: Option<PipBoySequence>,
}

/// What a sequence file's controller sequence says, as the engine read it
/// ([`Game::set_sequence_info`]).
#[derive(Debug, Clone, PartialEq)]
pub struct SequenceInfo {
    pub name: String,
    pub accum_root: String,
    pub frequency: f64,
    pub begin: f64,
    pub end: f64,
    /// nif.xml CycleType: 0 loop, 1 reverse, 2 clamp.
    pub cycle: i64,
    pub text_keys: Vec<(f64, String)>,
}

/// [design] The first-person arm's device clip is posed by the engine's Pip-Boy
/// state machine. Keep its visible pose and a script seek on that same clip.
#[derive(Debug)]
pub struct PipBoySequence {
    pub path: String,
    pub time: f64,
    pub seek: Option<f32>,
}

/// A sequence's text keys: time and text, in time order.
pub type TextKeys = Vec<(f64, String)>;

/// What a script asks of a clip the engine plays by itself.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ClipChange {
    /// Go to this clip time (SetAnimCurrentTime).
    Time(f32),
    /// This share of the pose until the clip starts again (SetAnimWeight).
    Weight(f32),
}

/// One [`ClipChange`]: whose clip, the player's view, and the file (a map key's path).
#[derive(Debug, Clone, PartialEq)]
pub struct ClipAsk {
    pub actor: FormId,
    pub first: bool,
    pub path: String,
    pub change: ClipChange,
}

/// The most asks kept for an engine that does not take them [design].
const CLIP_ASKS_MAX: usize = 64;

/// The text keys scripts gave one file: `set` in place of the file's (`None`: the file's
/// own), `added` beside them for every actor, and `own` in place of both for one actor.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct KeyEdit {
    pub path: String,
    pub set: Option<TextKeys>,
    pub added: TextKeys,
    pub own: Vec<(FormId, TextKeys)>,
}

impl KnvseState {
    /// Keep an ask for the engine; the oldest goes when nothing takes them.
    pub fn ask_clip(&mut self, ask: ClipAsk) {
        if self.clip_asks.len() >= CLIP_ASKS_MAX {
            self.clip_asks.remove(0);
        }
        self.clip_asks.push(ask);
    }

    /// A script changed text keys: a number no state had before, so a game loaded over
    /// this one is told apart too.
    pub fn text_keys_changed(&mut self) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.text_key_changes = NEXT.fetch_add(1, Ordering::Relaxed);
    }

    /// Every file with text keys from scripts.
    pub fn key_edits(&self) -> Vec<KeyEdit> {
        let paths: BTreeSet<&String> = self.text_keys.keys().map(|(_, p)| p).chain(self.added_text_keys.keys()).collect();
        paths
            .into_iter()
            .map(|p| KeyEdit {
                path: p.clone(),
                set: self.text_keys.get(&(None, p.clone())).cloned(),
                added: self.added_text_keys.get(p).cloned().unwrap_or_default(),
                own: self.text_keys.iter().filter(|((_, q), _)| q == p).filter_map(|((a, _), k)| Some(((*a)?, k.clone()))).collect(),
            })
            .collect()
    }
}

/// `keys` with `added` among them, in time order.
pub fn with_added(mut keys: TextKeys, added: &[(f64, String)]) -> TextKeys {
    keys.extend_from_slice(added);
    keys.sort_by(|x, y| x.0.total_cmp(&y.0));
    keys
}

impl Game<'_> {
    /// The device animates while its menu holds the world. Other actors/views keep
    /// game time; neither loading nor unrelated menus adds time here (pipboy.md §2).
    pub fn advance_first_person_menu_clock(&mut self) {
        let dt = self.cfg.frame_seconds;
        if !self.loading && self.in_menu() && self.menu_open(crate::game::menus::PIPBOY) && dt.is_finite() && dt > 0.0 {
            self.knvse.first_person_menu_seconds += dt;
        }
    }
}
