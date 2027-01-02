//! Shared casino and co-op match table layers built on top of `nvf_play::coop_tables`.

pub use nvf_play::coop_tables::{
    game, is_beat_game, native_on, read_view, view_blob, OpenTable, TableView, Tables, R, W,
    VIEW_EVERY, VIEW_GAP, VIEW_MAX, VIEW_STALE, WATCH_RANGE,
};

pub mod blackjack;
pub mod matches;
pub mod poker;
pub mod roulette;
pub mod slots;
pub use matches::*;
