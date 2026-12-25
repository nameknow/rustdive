//! Modular 0-token local game & logic engines.
//!
//! Each engine lives in its own dedicated folder under `src/engines/<name>/mod.rs`
//! and implements `crate::skills::Skill` so it runs locally before any LLM call.

pub mod chess;
pub mod game_2048;
pub mod sudoku;

use crate::local_engine::LocalDecisionEngine;

/// Registers all modular 0-token engines on `LocalDecisionEngine`.
pub fn register_engines(engine: &mut LocalDecisionEngine, stockfish_path: Option<String>) {
    engine.register(Box::new(chess::ChessSkill::with_stockfish_path(
        stockfish_path,
    )));
    engine.register(Box::new(sudoku::SudokuSkill::new()));
    engine.register(Box::new(game_2048::Game2048Skill::new()));
}
