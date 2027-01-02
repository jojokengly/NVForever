//! Dependency-inverted hook seams between `nvf-play` and `nvf-minigames`.
//!
//! `nvf-play` has zero dependency on `nvf-minigames`. Core play systems inspect
//! lightweight state published in [`MinigameState`], emit shared messages
//! ([`OpenPoker`], [`BottleUsed`]), exchange co-op Caravan wire traffic through
//! [`caravan_pvp::PvpWire`], or invoke optional read-only hooks registered by
//! `nvf_minigames::MinigamesPlugin`.

use crate::pad::MenuAt;
use crate::sim::SimState;
use bevy::prelude::*;
use fnv_sim::FormId;
use std::sync::OnceLock;

/// MenuMode code for blackjack (`fnv_game::blackjack::MENU_CODE`).
pub const MENU_BLACKJACK: u16 = fnv_game::blackjack::MENU_CODE;
/// MenuMode code for Caravan (`fnv_game::caravan::MENU_CODE`).
pub const MENU_CARAVAN: u16 = fnv_game::caravan::MENU_CODE;
/// MenuMode code for roulette (`fnv_game::roulette::MENU_CODE`).
pub const MENU_ROULETTE: u16 = fnv_game::roulette::MENU_CODE;
/// MenuMode code for slot machines (`fnv_game::slots::MENU_CODE`).
pub const MENU_SLOTS: u16 = fnv_game::slots::MENU_CODE;

/// The casino whose cards, felt and name are used at a poker table (docs/design/poker.md §5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PokerCasino {
    Tops,
    Gomorrah,
    UltraLuxe,
    Lucky38,
    Plain,
}

impl PokerCasino {
    pub fn from_letter(s: &str) -> Option<PokerCasino> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "" | "t" | "tops" => PokerCasino::Tops,
            "g" | "gomorrah" => PokerCasino::Gomorrah,
            "u" | "ultraluxe" | "ultra-luxe" => PokerCasino::UltraLuxe,
            "l" | "lucky38" => PokerCasino::Lucky38,
            "b" | "plain" => PokerCasino::Plain,
            _ => return None,
        })
    }

    /// The deck's letter in the card textures' names.
    pub fn deck(self) -> char {
        match self {
            PokerCasino::Tops => 't',
            PokerCasino::Gomorrah => 'g',
            PokerCasino::UltraLuxe => 'u',
            PokerCasino::Lucky38 => 'l',
            PokerCasino::Plain => 'b',
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            PokerCasino::Tops => "The Tops",
            PokerCasino::Gomorrah => "Gomorrah",
            PokerCasino::UltraLuxe => "The Ultra-Luxe",
            PokerCasino::Lucky38 => "Lucky 38",
            PokerCasino::Plain => "Card Table",
        }
    }

    /// The casino's name printed on the felt, if the game has one for it.
    pub fn logo(self) -> Option<&'static str> {
        match self {
            PokerCasino::Tops => Some("textures\\terminals\\nv_blackjack\\nv_blackjack-casino-logo01.dds"),
            PokerCasino::Gomorrah => Some("textures\\terminals\\nv_blackjack\\nv_blackjack-casino-logo02.dds"),
            PokerCasino::UltraLuxe => Some("textures\\terminals\\nv_blackjack\\nv_blackjack-casino-logo03.dds"),
            _ => None,
        }
    }

    pub fn felt(self) -> &'static str {
        match self {
            PokerCasino::UltraLuxe => "textures\\terminals\\nv_blackjack\\nv_blackjack-table02u.dds",
            _ => "textures\\terminals\\nv_blackjack\\nv_blackjack-table02.dds",
        }
    }

    pub fn card_texture(self, card: fnv_game::poker::Card) -> String {
        let d = self.deck();
        format!("textures\\terminals\\nv_playingcards\\deck{d}\\card{d}_{}.dds", card.texture_code())
    }

    pub fn back_texture(self) -> String {
        let d = self.deck();
        format!("textures\\terminals\\nv_playingcards\\deck{d}\\card{d}_back.dds")
    }
}

/// Ask for the poker table (from the console or a test aid).
#[derive(Message, Clone, Copy, Debug)]
pub struct OpenPoker {
    pub casino: PokerCasino,
    /// The poker table in the world it was opened at, if any.
    pub table: Option<FormId>,
}

/// A drinking contest's bottle was activated in the world (`crate::activate`).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct BottleUsed {
    pub bottle: u32,
}

/// Shared Caravan PvP wire state exchanged between `coop_social` and `nvf_minigames::caravan`.
/// Re-exported at `nvf_play::caravan` so `coop_social` needs no dependency on `nvf-minigames`.
pub mod caravan_pvp {
    use bevy::prelude::*;
    use fnv_game::caravan::{Move, MIN_DECK};
    use fnv_sim::FormId;
    use fnv_util::words::trf;

    /// The menu's code to scripts (caravan.md §1).
    pub const MENU_CARAVAN: u16 = fnv_game::caravan::MENU_CODE;

    /// A game against another player, between the Caravan menu and `crate::coop_social`.
    #[derive(Resource, Default, Debug)]
    pub struct PvpWire {
        /// Open the menu against this player (taken when it can open).
        pub open: Option<PvpOpen>,
        /// For the other player, in order.
        pub out: Vec<PvpOut>,
        /// From the other player (moves already in this game's frame).
        pub inbox: Vec<PvpIn>,
        /// A game against another player is open (set by the menu, cleared when it closes).
        pub playing: Option<u8>,
    }

    #[derive(Debug, Clone, PartialEq)]
    pub struct PvpOpen {
        pub mate: u8,
        pub name: String,
        /// The other player's stand-in here, for the logs.
        pub reference: FormId,
        /// This player invited: its deck is side 0 of the dealt game, and it proposes the stake.
        pub leads: bool,
        pub seed: u64,
    }

    #[derive(Debug, Clone, PartialEq)]
    pub enum PvpOut {
        /// This player's caps and the stake it offers; `agreed`: the inviter's announcement.
        Bet { funds: u32, offer: Option<u32>, agreed: bool },
        Deck(Vec<FormId>),
        Move(Move),
        /// Gave up, or left before the game.
        Forfeit,
    }

    #[derive(Debug, Clone, PartialEq)]
    pub enum PvpIn {
        Bet { funds: u32, offer: Option<u32>, agreed: bool },
        Deck(Vec<FormId>),
        Move(Move),
        /// The other player gave up, left, or went away.
        Forfeit,
        /// This player's own link to the session dropped: the one who disconnects loses.
        Dropped,
    }

    /// The line shown when the menu does not open [hypothesis: the words are NVForever's].
    pub fn refusal_line(owned: usize) -> String {
        trf("You need at least {n} Caravan cards to play (you have {owned}).", &[("n", &MIN_DECK), ("owned", &owned)])
    }
}

/// Read-only snapshot of active minigame screens published by `nvf-minigames` for core
/// `nvf-play` systems (`script::hold_player`, `pad`, `ambient`, `music`, `hud`, `reticle`,
/// `world_marks`).
#[derive(Resource, Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct MinigameState {
    /// True while a minigame screen holds `PlayState::Menu` (blackjack, roulette, slots,
    /// poker, caravan, darts, fillet, or pool).
    pub table_open: bool,
    /// True while the poker table is open (holds world ambient loops and place music).
    pub poker_open: bool,
    /// Controller hint page while poker is open (`PokerScreen::hint_at`).
    pub poker_hint: Option<MenuAt>,
    /// Controller hint page while Caravan is open (`CaravanScreen::hint_at`).
    pub caravan_hint: Option<MenuAt>,
    /// True while an arm-wrestling screen card is open (hides crosshair rollover prompts).
    pub armwrestle_open: bool,
    /// True while an arm-wrestling bout HUD owns the screen (hides player HUD and crosshair).
    pub armwrestle_hud: bool,
    /// True while a drinking contest screen or win stage is active (hides co-op name tags).
    pub drink_contest_active: bool,
}

/// Optional callback returning `(name, prompt)` when a placed reference is a swapped poker table.
pub type PokerTableHook = fn(&SimState, FormId) -> Option<(&'static str, &'static str)>;

static POKER_TABLE_HOOK: OnceLock<PokerTableHook> = OnceLock::new();

pub fn register_poker_table_hook(hook: PokerTableHook) {
    let _ = POKER_TABLE_HOOK.set(hook);
}

pub fn poker_table_name(sim: &SimState, form_id: FormId) -> Option<&'static str> {
    POKER_TABLE_HOOK.get().and_then(|hook| hook(sim, form_id)).map(|(name, _)| name)
}

pub fn poker_table_prompt(sim: &SimState, form_id: FormId) -> Option<&'static str> {
    POKER_TABLE_HOOK.get().and_then(|hook| hook(sim, form_id)).map(|(_, prompt)| prompt)
}

/// Optional callback checking whether a world reference is claimed by a co-op match table
/// (darts board, Five Finger Fillet knife, or pool table).
pub type MatchTableClaimsHook = fn(&SimState, u32) -> bool;

static MATCH_TABLE_CLAIMS_HOOK: OnceLock<MatchTableClaimsHook> = OnceLock::new();

pub fn register_match_table_claims_hook(hook: MatchTableClaimsHook) {
    let _ = MATCH_TABLE_CLAIMS_HOOK.set(hook);
}

pub fn claims_match_table(sim: &SimState, form_id: u32) -> bool {
    MATCH_TABLE_CLAIMS_HOOK.get().is_some_and(|hook| hook(sim, form_id))
}
