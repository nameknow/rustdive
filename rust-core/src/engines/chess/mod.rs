use std::collections::HashMap;
use std::time::{Duration, Instant};

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use shakmaty::fen::Fen;
use shakmaty::san::SanPlus;
use shakmaty::uci::UciMove;
use shakmaty::{
    Board, CastlingMode, Chess, Color, EnPassantMode, File, Move, Piece, Position, Rank, Role,
    Square,
};

use crate::bridge::{CancelHandle, DeviceExecutor, StatusCallback};
use crate::skills::stockfish_uci::{StockfishConfig, StockfishUci, UciScore};
use crate::skills::{
    normalize_command, sleep_cancellable_blocking, turkish_ascii_fold, Skill, SkillContext,
    SkillOutcome,
};

pub const DEFAULT_SEARCH_DEPTH: u8 = 6;
pub const DEFAULT_SEARCH_BUDGET_MS: u64 = 240;
pub const DEFAULT_STOCKFISH_MOVETIME_MS: u64 = 150;
const MAX_QUIESCENCE_DEPTH: u8 = 6;
const MAX_PLY: usize = 32;
const TT_SIZE: usize = 1 << 15; // 32,768 entries (~768 KB)
const TT_MASK: usize = TT_SIZE - 1;
const INF_SCORE: i32 = 32_000;
const MATE_SCORE: i32 = 30_000;
const OWN_PACKAGE_NAME: &str = "com.rustdive.app";

const FILES: [File; 8] = [
    File::A,
    File::B,
    File::C,
    File::D,
    File::E,
    File::F,
    File::G,
    File::H,
];

const RANKS: [Rank; 8] = [
    Rank::First,
    Rank::Second,
    Rank::Third,
    Rank::Fourth,
    Rank::Fifth,
    Rank::Sixth,
    Rank::Seventh,
    Rank::Eighth,
];

const PST_PAWN: [i32; 64] = [
    0, 0, 0, 0, 0, 0, 0, 0,
    5, 10, 10, -20, -20, 10, 10, 5,
    5, -5, -10, 0, 0, -10, -5, 5,
    0, 0, 0, 20, 20, 0, 0, 0,
    5, 5, 10, 25, 25, 10, 5, 5,
    10, 10, 20, 30, 30, 20, 10, 10,
    50, 50, 50, 50, 50, 50, 50, 50,
    0, 0, 0, 0, 0, 0, 0, 0,
];

const PST_KNIGHT: [i32; 64] = [
    -50, -40, -30, -30, -30, -30, -40, -50,
    -40, -20, 0, 5, 5, 0, -20, -40,
    -30, 5, 10, 15, 15, 10, 5, -30,
    -30, 0, 15, 20, 20, 15, 0, -30,
    -30, 5, 15, 20, 20, 15, 5, -30,
    -30, 0, 10, 15, 15, 10, 0, -30,
    -40, -20, 0, 0, 0, 0, -20, -40,
    -50, -40, -30, -30, -30, -30, -40, -50,
];

const PST_BISHOP: [i32; 64] = [
    -20, -10, -10, -10, -10, -10, -10, -20,
    -10, 5, 0, 0, 0, 0, 5, -10,
    -10, 10, 10, 10, 10, 10, 10, -10,
    -10, 0, 10, 10, 10, 10, 0, -10,
    -10, 5, 5, 10, 10, 5, 5, -10,
    -10, 0, 5, 10, 10, 5, 0, -10,
    -10, 0, 0, 0, 0, 0, 0, -10,
    -20, -10, -10, -10, -10, -10, -10, -20,
];

const PST_ROOK: [i32; 64] = [
    0, 0, 5, 10, 10, 5, 0, 0,
    -5, 0, 0, 0, 0, 0, 0, -5,
    -5, 0, 0, 0, 0, 0, 0, -5,
    -5, 0, 0, 0, 0, 0, 0, -5,
    -5, 0, 0, 0, 0, 0, 0, -5,
    -5, 0, 0, 0, 0, 0, 0, -5,
    5, 10, 10, 10, 10, 10, 10, 5,
    0, 0, 0, 5, 5, 0, 0, 0,
];

const PST_QUEEN: [i32; 64] = [
    -20, -10, -10, -5, -5, -10, -10, -20,
    -10, 0, 5, 0, 0, 0, 0, -10,
    -10, 5, 5, 5, 5, 5, 0, -10,
    0, 0, 5, 5, 5, 5, 0, -5,
    -5, 0, 5, 5, 5, 5, 0, -5,
    -10, 0, 5, 5, 5, 5, 0, -10,
    -10, 0, 0, 0, 0, 0, 0, -10,
    -20, -10, -10, -5, -5, -10, -10, -20,
];

const PST_KING_MG: [i32; 64] = [
    20, 30, 10, 0, 0, 10, 30, 20,
    20, 20, 0, 0, 0, 0, 20, 20,
    -10, -20, -20, -20, -20, -20, -20, -10,
    -20, -30, -30, -40, -40, -30, -30, -20,
    -30, -40, -40, -50, -50, -40, -40, -30,
    -30, -40, -40, -50, -50, -40, -40, -30,
    -30, -40, -40, -50, -50, -40, -40, -30,
    -30, -40, -40, -50, -50, -40, -40, -30,
];

const PST_KING_EG: [i32; 64] = [
    -50, -30, -30, -30, -30, -30, -30, -50,
    -30, -20, 0, 0, 0, 0, -20, -30,
    -30, -10, 20, 30, 30, 20, -10, -30,
    -30, -10, 30, 40, 40, 30, -10, -30,
    -30, -10, 30, 40, 40, 30, -10, -30,
    -30, -10, 20, 30, 30, 20, -10, -30,
    -30, -20, -10, 0, 0, -10, -20, -30,
    -50, -40, -30, -20, -20, -30, -40, -50,
];

const PASSED_PAWN_BONUS: [i32; 8] = [0, 10, 20, 35, 60, 100, 150, 0];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BestMove {
    pub uci: String,
    pub san: String,
    pub from: Square,
    pub to: Square,
    pub promotion: Option<Role>,
    pub ends_game: bool,
    pub score_cp: i32,
    pub depth: u8,
    pub is_mate: bool,
    pub engine: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TtFlag {
    Empty,
    Exact,
    LowerBound,
    UpperBound,
}

#[derive(Debug, Clone, Copy)]
struct TtEntry {
    key: u64,
    score: i32,
    depth: u8,
    flag: TtFlag,
    best_move: Option<Move>,
}

impl Default for TtEntry {
    fn default() -> Self {
        Self {
            key: 0,
            score: 0,
            depth: 0,
            flag: TtFlag::Empty,
            best_move: None,
        }
    }
}

#[inline]
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn role_index(role: Role) -> u64 {
    match role {
        Role::Pawn => 1,
        Role::Knight => 2,
        Role::Bishop => 3,
        Role::Rook => 4,
        Role::Queen => 5,
        Role::King => 6,
    }
}

fn position_hash(pos: &Chess) -> u64 {
    let mut h = 0u64;
    for (sq, piece) in pos.board().iter() {
        let color_bit = if piece.color == Color::Black { 1u64 } else { 0u64 };
        let code = ((sq as u64) << 4) | (color_bit << 3) | role_index(piece.role);
        h ^= splitmix64(code.wrapping_add(1));
    }
    if pos.turn() == Color::Black {
        h ^= 0xD6E8_FEB8_6659_FD93;
    }
    h
}

fn board_only_hash(pos: &Chess) -> u64 {
    let mut h = 0u64;
    for (sq, piece) in pos.board().iter() {
        let color_bit = if piece.color == Color::Black { 1u64 } else { 0u64 };
        let code = ((sq as u64) << 4) | (color_bit << 3) | role_index(piece.role);
        h ^= splitmix64(code.wrapping_add(1));
    }
    h
}

fn role_value(role: Role) -> i32 {
    match role {
        Role::Pawn => 100,
        Role::Knight => 320,
        Role::Bishop => 335,
        Role::Rook => 500,
        Role::Queen => 920,
        Role::King => 20_000,
    }
}

fn phase_weight(role: Role) -> i32 {
    match role {
        Role::Knight | Role::Bishop => 1,
        Role::Rook => 2,
        Role::Queen => 4,
        Role::Pawn | Role::King => 0,
    }
}

fn pst_value(role: Role, color: Color, sq: Square, eg_weight: i32) -> i32 {
    let file = sq.file() as usize;
    let rank = match color {
        Color::White => sq.rank() as usize,
        Color::Black => 7 - (sq.rank() as usize),
    };
    let idx = rank * 8 + file;
    match role {
        Role::Pawn => PST_PAWN[idx],
        Role::Knight => PST_KNIGHT[idx],
        Role::Bishop => PST_BISHOP[idx],
        Role::Rook => PST_ROOK[idx],
        Role::Queen => PST_QUEEN[idx],
        Role::King => {
            let mg = PST_KING_MG[idx];
            let eg = PST_KING_EG[idx];
            (mg * (24 - eg_weight) + eg * eg_weight) / 24
        }
    }
}

fn center_manhattan_distance(sq: Square) -> i32 {
    let f = sq.file() as i32;
    let r = sq.rank() as i32;
    let df = (f - 3).abs().min((f - 4).abs());
    let dr = (r - 3).abs().min((r - 4).abs());
    df + dr
}

fn manhattan_distance(a: Square, b: Square) -> i32 {
    ((a.file() as i32) - (b.file() as i32)).abs() + ((a.rank() as i32) - (b.rank() as i32)).abs()
}

fn evaluate(pos: &Chess) -> i32 {
    let mut phase = 0i32;
    let mut white_material = 0i32;
    let mut black_material = 0i32;
    let mut white_bishops = 0u8;
    let mut black_bishops = 0u8;
    let mut white_king: Option<Square> = None;
    let mut black_king: Option<Square> = None;
    let mut white_pawn_files = [0u8; 8];
    let mut black_pawn_files = [0u8; 8];
    let mut white_pawns: Vec<Square> = Vec::with_capacity(8);
    let mut black_pawns: Vec<Square> = Vec::with_capacity(8);
    let mut white_rooks: Vec<Square> = Vec::with_capacity(2);
    let mut black_rooks: Vec<Square> = Vec::with_capacity(2);

    for (sq, piece) in pos.board().iter() {
        phase += phase_weight(piece.role);
        let val = role_value(piece.role);
        match piece.color {
            Color::White => {
                if piece.role != Role::King {
                    white_material += val;
                }
                match piece.role {
                    Role::Bishop => white_bishops += 1,
                    Role::King => white_king = Some(sq),
                    Role::Pawn => {
                        white_pawn_files[sq.file() as usize] += 1;
                        white_pawns.push(sq);
                    }
                    Role::Rook => white_rooks.push(sq),
                    _ => {}
                }
            }
            Color::Black => {
                if piece.role != Role::King {
                    black_material += val;
                }
                match piece.role {
                    Role::Bishop => black_bishops += 1,
                    Role::King => black_king = Some(sq),
                    Role::Pawn => {
                        black_pawn_files[sq.file() as usize] += 1;
                        black_pawns.push(sq);
                    }
                    Role::Rook => black_rooks.push(sq),
                    _ => {}
                }
            }
        }
    }

    let eg_weight = 24 - phase.clamp(0, 24);
    let mut white_score = white_material;
    let mut black_score = black_material;

    for (sq, piece) in pos.board().iter() {
        let pst = pst_value(piece.role, piece.color, sq, eg_weight);
        match piece.color {
            Color::White => white_score += pst,
            Color::Black => black_score += pst,
        }
    }

    if white_bishops >= 2 {
        white_score += 35;
    }
    if black_bishops >= 2 {
        black_score += 35;
    }

    for f in 0..8 {
        if white_pawn_files[f] > 1 {
            white_score -= 12 * (white_pawn_files[f] as i32 - 1);
        }
        if black_pawn_files[f] > 1 {
            black_score -= 12 * (black_pawn_files[f] as i32 - 1);
        }
    }
    for &sq in &white_pawns {
        let f = sq.file() as i32;
        let r = sq.rank() as i32;
        let blocked = black_pawns
            .iter()
            .any(|&bp| (bp.file() as i32 - f).abs() <= 1 && (bp.rank() as i32) > r);
        if !blocked {
            white_score += PASSED_PAWN_BONUS[r as usize];
        }
    }
    for &sq in &black_pawns {
        let f = sq.file() as i32;
        let r = sq.rank() as i32;
        let blocked = white_pawns
            .iter()
            .any(|&wp| (wp.file() as i32 - f).abs() <= 1 && (wp.rank() as i32) < r);
        if !blocked {
            black_score += PASSED_PAWN_BONUS[(7 - r) as usize];
        }
    }

    for &sq in &white_rooks {
        let f = sq.file() as usize;
        if white_pawn_files[f] == 0 {
            white_score += if black_pawn_files[f] == 0 { 22 } else { 10 };
        }
    }
    for &sq in &black_rooks {
        let f = sq.file() as usize;
        if black_pawn_files[f] == 0 {
            black_score += if white_pawn_files[f] == 0 { 22 } else { 10 };
        }
    }

    if let (Some(wk), Some(bk)) = (white_king, black_king) {
        let mat_diff = white_material - black_material;
        if mat_diff >= 300 && black_material <= 600 {
            white_score += center_manhattan_distance(bk) * 14 + (14 - manhattan_distance(wk, bk)) * 6;
        } else if mat_diff <= -300 && white_material <= 600 {
            black_score += center_manhattan_distance(wk) * 14 + (14 - manhattan_distance(wk, bk)) * 6;
        }
    }

    match pos.turn() {
        Color::White => white_score - black_score,
        Color::Black => black_score - white_score,
    }
}

/// Maps a `shakmaty::Move` to tap source & destination squares.
/// For castling, `shakmaty` uses `rook` as `Move::to()`, so we remap to king's final square (`g`/`c`).
pub fn move_tap_squares(m: Move, turn: Color) -> Option<(Square, Square)> {
    match m {
        Move::Castle { king, rook } => {
            let dest_file = if king < rook { File::G } else { File::C };
            let rank = match turn {
                Color::White => Rank::First,
                Color::Black => Rank::Eighth,
            };
            Some((king, Square::from_coords(dest_file, rank)))
        }
        _ => Some((m.from()?, m.to())),
    }
}

fn move_order_score(m: Move, tt_move: Option<Move>, killers: &[Option<Move>; 2]) -> i32 {
    if tt_move == Some(m) {
        return 1_000_000;
    }
    let mut score = 0i32;
    if let Some(promo) = m.promotion() {
        score += 30_000 + role_value(promo);
    }
    if let Some(victim) = m.capture() {
        score += 20_000 + role_value(victim) * 10 - role_value(m.role());
    } else if killers[0] == Some(m) {
        score += 9_000;
    } else if killers[1] == Some(m) {
        score += 8_000;
    }
    if m.is_castle() {
        score += 600;
    }
    let to = m.to();
    let f = to.file() as i32;
    let r = to.rank() as i32;
    if (2..=5).contains(&f) && (2..=5).contains(&r) {
        score += 35;
    }
    score
}

#[inline]
fn score_to_tt(score: i32, ply: i32) -> i32 {
    if score > MATE_SCORE - 200 {
        score + ply
    } else if score < -MATE_SCORE + 200 {
        score - ply
    } else {
        score
    }
}

#[inline]
fn score_from_tt(score: i32, ply: i32) -> i32 {
    if score > MATE_SCORE - 200 {
        score - ply
    } else if score < -MATE_SCORE + 200 {
        score + ply
    } else {
        score
    }
}

struct SearchState {
    deadline: Instant,
    nodes: u64,
    aborted: bool,
    allow_abort: bool,
    tt: Vec<TtEntry>,
    killers: [[Option<Move>; 2]; MAX_PLY],
}

impl SearchState {
    fn new(deadline: Instant) -> Self {
        Self {
            deadline,
            nodes: 0,
            aborted: false,
            allow_abort: false,
            tt: vec![TtEntry::default(); TT_SIZE],
            killers: [[None; 2]; MAX_PLY],
        }
    }

    #[inline]
    fn check_abort(&mut self) -> bool {
        if !self.allow_abort {
            return false;
        }
        self.nodes += 1;
        if self.nodes & 511 == 0 && Instant::now() >= self.deadline {
            self.aborted = true;
        }
        self.aborted
    }

    #[inline]
    fn record_killer(&mut self, ply: usize, m: Move) {
        if ply < MAX_PLY && self.killers[ply][0] != Some(m) {
            self.killers[ply][1] = self.killers[ply][0];
            self.killers[ply][0] = Some(m);
        }
    }
}

fn quiescence(pos: &Chess, mut alpha: i32, beta: i32, qdepth: u8, state: &mut SearchState) -> i32 {
    if state.check_abort() {
        return 0;
    }
    let stand_pat = evaluate(pos);
    if qdepth == 0 {
        return stand_pat;
    }
    if stand_pat >= beta {
        return beta;
    }
    if stand_pat + 980 < alpha {
        return alpha;
    }
    if stand_pat > alpha {
        alpha = stand_pat;
    }

    let mut captures = pos.capture_moves();
    let empty_killers = [None; 2];
    captures.sort_by_cached_key(|&m| -move_order_score(m, None, &empty_killers));

    for m in captures {
        let mut next = pos.clone();
        next.play_unchecked(m);
        let score = -quiescence(&next, -beta, -alpha, qdepth - 1, state);
        if state.aborted {
            return 0;
        }
        if score >= beta {
            return beta;
        }
        if score > alpha {
            alpha = score;
        }
    }
    alpha
}

fn negamax(
    pos: &Chess,
    mut depth: u8,
    ply: i32,
    mut alpha: i32,
    beta: i32,
    state: &mut SearchState,
) -> i32 {
    if state.check_abort() {
        return 0;
    }
    let orig_alpha = alpha;
    let key = position_hash(pos);
    let tt_idx = (key as usize) & TT_MASK;
    let tt_entry = state.tt[tt_idx];
    let mut tt_move = None;

    if tt_entry.flag != TtFlag::Empty && tt_entry.key == key {
        tt_move = tt_entry.best_move;
        if tt_entry.depth >= depth {
            let tt_score = score_from_tt(tt_entry.score, ply);
            match tt_entry.flag {
                TtFlag::Exact => return tt_score,
                TtFlag::LowerBound if tt_score >= beta => return tt_score,
                TtFlag::UpperBound if tt_score <= alpha => return tt_score,
                _ => {}
            }
        }
    }

    let moves = pos.legal_moves();
    let in_check = pos.is_check();
    if moves.is_empty() {
        return if in_check { -MATE_SCORE + ply } else { 0 };
    }

    if in_check && ply < 12 {
        depth = depth.saturating_add(1);
    }

    if depth == 0 || ply as usize >= MAX_PLY - 1 {
        return quiescence(pos, alpha, beta, MAX_QUIESCENCE_DEPTH, state);
    }

    let killers = if (ply as usize) < MAX_PLY {
        state.killers[ply as usize]
    } else {
        [None; 2]
    };

    let mut ordered = moves;
    ordered.sort_by_cached_key(|&m| -move_order_score(m, tt_move, &killers));

    let mut best = -INF_SCORE;
    let mut best_move = None;

    for (idx, m) in ordered.into_iter().enumerate() {
        let mut next = pos.clone();
        next.play_unchecked(m);

        let is_quiet = m.capture().is_none() && m.promotion().is_none();
        let gives_check = next.is_check();

        let score = if idx == 0 {
            -negamax(&next, depth - 1, ply + 1, -beta, -alpha, state)
        } else {
            let reduction = if depth >= 3 && idx >= 4 && !in_check && is_quiet && !gives_check {
                1u8
            } else {
                0u8
            };
            let mut s = -negamax(
                &next,
                depth - 1 - reduction,
                ply + 1,
                -alpha - 1,
                -alpha,
                state,
            );
            if !state.aborted && s > alpha && reduction > 0 {
                s = -negamax(&next, depth - 1, ply + 1, -alpha - 1, -alpha, state);
            }
            if !state.aborted && s > alpha && s < beta {
                s = -negamax(&next, depth - 1, ply + 1, -beta, -alpha, state);
            }
            s
        };

        if state.aborted {
            return 0;
        }
        if score > best {
            best = score;
            best_move = Some(m);
        }
        if score > alpha {
            alpha = score;
        }
        if alpha >= beta {
            if is_quiet {
                state.record_killer(ply as usize, m);
            }
            break;
        }
    }

    if !state.aborted {
        let flag = if best <= orig_alpha {
            TtFlag::UpperBound
        } else if best >= beta {
            TtFlag::LowerBound
        } else {
            TtFlag::Exact
        };
        state.tt[tt_idx] = TtEntry {
            key,
            score: score_to_tt(best, ply),
            depth,
            flag,
            best_move,
        };
    }

    best
}

fn find_best_move_with_history(
    pos: &Chess,
    max_depth: u8,
    budget: Duration,
    seen_hashes: &HashMap<u64, u8>,
) -> Result<BestMove, String> {
    let legal = pos.legal_moves();
    if legal.is_empty() {
        return if pos.is_check() {
            Err("Mat durumu: oynanacak yasal hamle yok.".to_string())
        } else {
            Err("Pat / oyun sonu: oynanacak yasal hamle yok.".to_string())
        };
    }

    if legal.len() == 1 {
        let only = legal[0];
        let (from, to) =
            move_tap_squares(only, pos.turn()).ok_or_else(|| "Geçersiz hamle karesi.".to_string())?;
        let mut after_pos = pos.clone();
        after_pos.play_unchecked(only);
        let ends_game = after_pos.legal_moves().is_empty();
        let score_cp = if ends_game && after_pos.is_check() {
            MATE_SCORE - 1
        } else {
            -evaluate(&after_pos)
        };
        return Ok(BestMove {
            uci: UciMove::from_standard(only).to_string(),
            san: SanPlus::from_move(pos.clone(), only).to_string(),
            from,
            to,
            promotion: only.promotion(),
            ends_game,
            score_cp,
            depth: 1,
            is_mate: score_cp.abs() >= MATE_SCORE - 100,
            engine: "Rust",
        });
    }

    let target_depth = max_depth.clamp(1, 8);
    let start = Instant::now();
    let deadline = start + budget;
    let mut best_move = legal[0];
    let mut best_score = 0i32;
    let mut completed_depth = 0u8;
    let mut state = SearchState::new(deadline);

    for depth in 1..=target_depth {
        state.aborted = false;
        state.allow_abort = depth > 1;

        let mut ordered = pos.legal_moves();
        let root_killers = state.killers[0];
        ordered.sort_by_cached_key(|&m| -move_order_score(m, Some(best_move), &root_killers));

        let mut alpha = -INF_SCORE;
        let beta = INF_SCORE;
        let mut iter_best_move = ordered[0];
        let mut iter_best_score = -INF_SCORE;

        for (idx, m) in ordered.into_iter().enumerate() {
            let mut next = pos.clone();
            next.play_unchecked(m);

            let mut score = if idx == 0 {
                -negamax(&next, depth - 1, 1, -beta, -alpha, &mut state)
            } else {
                let mut s = -negamax(&next, depth - 1, 1, -alpha - 1, -alpha, &mut state);
                if !state.aborted && s > alpha && s < beta {
                    s = -negamax(&next, depth - 1, 1, -beta, -alpha, &mut state);
                }
                s
            };
            if state.aborted {
                break;
            }

            if score > 50 && score < MATE_SCORE - 200 {
                let next_hash = board_only_hash(&next);
                if let Some(&count) = seen_hashes.get(&next_hash) {
                    if count >= 1 {
                        score -= 250 * (count as i32);
                    }
                }
            }

            if score > iter_best_score {
                iter_best_score = score;
                iter_best_move = m;
            }
            if score > alpha {
                alpha = score;
            }
        }

        if state.aborted {
            break;
        }

        best_move = iter_best_move;
        best_score = iter_best_score;
        completed_depth = depth;

        if best_score.abs() >= MATE_SCORE - 10 {
            break;
        }
        if Instant::now() >= deadline {
            break;
        }
    }

    if !legal.contains(&best_move) {
        return Err("İç hata: hesaplanan hamle yasal listede değil.".to_string());
    }

    let (from, to) =
        move_tap_squares(best_move, pos.turn()).ok_or_else(|| "Geçersiz hamle karesi.".to_string())?;
    let mut after_pos = pos.clone();
    after_pos.play_unchecked(best_move);
    let ends_game = after_pos.legal_moves().is_empty();
    let uci = UciMove::from_standard(best_move).to_string();
    let san = SanPlus::from_move(pos.clone(), best_move).to_string();
    let is_mate = best_score.abs() >= MATE_SCORE - 100;

    Ok(BestMove {
        uci,
        san,
        from,
        to,
        promotion: best_move.promotion(),
        ends_game,
        score_cp: best_score,
        depth: completed_depth,
        is_mate,
        engine: "Rust",
    })
}

/// Computes the best legal move for `pos` using iterative-deepening PVS + TT + LMR + quiescence.
pub fn find_best_move(pos: &Chess, max_depth: u8, budget: Duration) -> Result<BestMove, String> {
    let empty = HashMap::new();
    find_best_move_with_history(pos, max_depth, budget, &empty)
}

/// Searches `pos` using an already-spawned Stockfish 19 UCI process and validates the move
/// against `shakmaty`'s legal move list.
fn search_with_stockfish(
    sf: &mut StockfishUci,
    pos: &Chess,
    movetime_ms: u64,
) -> Result<BestMove, String> {
    let legal = pos.legal_moves();
    if legal.is_empty() {
        return if pos.is_check() {
            Err("Mat durumu: oynanacak yasal hamle yok.".to_string())
        } else {
            Err("Pat / oyun sonu: oynanacak yasal hamle yok.".to_string())
        };
    }

    let fen = Fen::from_position(pos, EnPassantMode::Legal).to_string();
    let uci_res = sf.best_move_fen(&fen, Some(movetime_ms))?;

    let matched = legal
        .into_iter()
        .find(|m| UciMove::from_standard(*m).to_string() == uci_res.uci)
        .ok_or_else(|| format!("Stockfish yasal olmayan hamle döndürdü: {}", uci_res.uci))?;

    let (from, to) =
        move_tap_squares(matched, pos.turn()).ok_or_else(|| "Geçersiz hamle karesi.".to_string())?;
    let mut after_pos = pos.clone();
    after_pos.play_unchecked(matched);
    let ends_game = after_pos.legal_moves().is_empty();
    let san = SanPlus::from_move(pos.clone(), matched).to_string();

    let (score_cp, is_mate) = match uci_res.score {
        Some(UciScore::Cp(cp)) => (cp, false),
        Some(UciScore::Mate(m)) => {
            let plies = (m.abs().min(50) * 2).max(1);
            let s = if m >= 0 {
                MATE_SCORE - plies
            } else {
                -(MATE_SCORE - plies)
            };
            (s, true)
        }
        None => (0, false),
    };

    Ok(BestMove {
        uci: uci_res.uci,
        san,
        from,
        to,
        promotion: matched.promotion(),
        ends_game,
        score_cp,
        depth: uci_res.depth.unwrap_or(14).min(255) as u8,
        is_mate,
        engine: "SF19",
    })
}

pub fn format_score(bm: &BestMove) -> String {
    if bm.is_mate {
        let plies = MATE_SCORE.saturating_sub(bm.score_cp.abs());
        let moves = (plies + 1) / 2;
        if bm.score_cp >= 0 {
            format!("M{moves}")
        } else {
            format!("-M{moves}")
        }
    } else {
        let pawns = bm.score_cp as f32 / 100.0;
        if pawns >= 0.0 {
            format!("+{pawns:.2}")
        } else {
            format!("{pawns:.2}")
        }
    }
}

/// Converts a square (`a1..h8`) inside `bounds = (left, top, right, bottom)` to its screen tap center.
pub fn square_to_screen_xy(
    bounds: (i32, i32, i32, i32),
    sq: Square,
    black_at_bottom: bool,
) -> (i32, i32) {
    let (left, top, right, bottom) = bounds;
    let file_idx = sq.file() as i32;
    let rank_idx = sq.rank() as i32;
    let (col, row) = if black_at_bottom {
        (7 - file_idx, rank_idx)
    } else {
        (file_idx, 7 - rank_idx)
    };
    let x = left + ((2 * col + 1) * (right - left)) / 16;
    let y = top + ((2 * row + 1) * (bottom - top)) / 16;
    (x, y)
}

pub fn parse_rect_bounds(bounds: &str) -> Option<(i32, i32, i32, i32)> {
    let trimmed = bounds.trim();
    let rest = trimmed.strip_prefix('[')?;
    let (first, second) = rest.split_once("][")?;
    let second = second.strip_suffix(']')?;
    let (x1s, y1s) = first.split_once(',')?;
    let (x2s, y2s) = second.split_once(',')?;
    let x1: i32 = x1s.trim().parse().ok()?;
    let y1: i32 = y1s.trim().parse().ok()?;
    let x2: i32 = x2s.trim().parse().ok()?;
    let y2: i32 = y2s.trim().parse().ok()?;
    if x2 > x1 && y2 > y1 {
        Some((x1, y1, x2, y2))
    } else {
        None
    }
}

fn is_valid_piece_placement(token: &str) -> bool {
    let ranks: Vec<&str> = token.split('/').collect();
    if ranks.len() != 8 {
        return false;
    }
    for r in ranks {
        let mut count = 0u32;
        for ch in r.chars() {
            match ch {
                '1'..='8' => count += ch as u32 - '0' as u32,
                'p' | 'n' | 'b' | 'r' | 'q' | 'k' | 'P' | 'N' | 'B' | 'R' | 'Q' | 'K' => {
                    count += 1;
                }
                _ => return false,
            }
        }
        if count != 8 {
            return false;
        }
    }
    true
}

/// Extracts a valid FEN (or board-only piece placement auto-padded with defaults) from arbitrary text.
pub fn extract_fen_from_text(text: &str) -> Option<String> {
    let tokens: Vec<&str> = text
        .split_whitespace()
        .map(|t| t.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | '(' | ')' | '`')))
        .collect();

    for i in 0..tokens.len() {
        if !is_valid_piece_placement(tokens[i]) {
            continue;
        }
        let placement = tokens[i];
        let mut parts = vec![placement.to_string()];

        if i + 1 < tokens.len() && matches!(tokens[i + 1], "w" | "b") {
            parts.push(tokens[i + 1].to_string());
        } else {
            parts.push("w".to_string());
        }

        let turn_consumed = i + 1 < tokens.len() && matches!(tokens[i + 1], "w" | "b");
        let base = if turn_consumed { i + 2 } else { i + 1 };

        if base < tokens.len()
            && (tokens[base] == "-"
                || tokens[base]
                    .bytes()
                    .all(|b| matches!(b, b'K' | b'Q' | b'k' | b'q')))
        {
            parts.push(tokens[base].to_string());
        } else {
            parts.push("-".to_string());
        }

        if base + 1 < tokens.len()
            && (tokens[base + 1] == "-" || Square::from_ascii(tokens[base + 1].as_bytes()).is_ok())
        {
            parts.push(tokens[base + 1].to_string());
        } else {
            parts.push("-".to_string());
        }

        if base + 2 < tokens.len() && tokens[base + 2].parse::<u32>().is_ok() {
            parts.push(tokens[base + 2].to_string());
        } else {
            parts.push("0".to_string());
        }

        if base + 3 < tokens.len()
            && tokens[base + 3]
                .parse::<u32>()
                .map(|n| n >= 1)
                .unwrap_or(false)
        {
            parts.push(tokens[base + 3].to_string());
        } else {
            parts.push("1".to_string());
        }

        return Some(parts.join(" "));
    }
    None
}

pub fn parse_fen_position(fen_str: &str) -> Result<Chess, String> {
    let trimmed = fen_str.trim();
    let fen = Fen::from_ascii(trimmed.as_bytes())
        .map_err(|e| format!("Geçersiz FEN formatı: {e}"))?;
    fen.into_position::<Chess>(CastlingMode::Standard)
        .map_err(|e| format!("Geçersiz satranç pozisyonu: {e}"))
}

fn is_chess_foreground(foreground: &str) -> bool {
    let fg = foreground.to_ascii_lowercase();
    fg.contains("com.chess") || fg.contains("org.lichess")
}

fn xml_contains_chess_package(xml: &str) -> bool {
    xml.contains("package=\"com.chess") || xml.contains("package=\"org.lichess")
}

#[derive(Debug, Clone, Copy)]
struct ParsedPiece {
    sq: Square,
    piece: Piece,
    rect: (i32, i32, i32, i32),
}

impl ParsedPiece {
    fn center_y(&self) -> i32 {
        (self.rect.1 + self.rect.3) / 2
    }
}

fn board_signature(pieces: &[ParsedPiece]) -> Vec<(Square, Piece)> {
    let mut sig: Vec<(Square, Piece)> = pieces.iter().map(|p| (p.sq, p.piece)).collect();
    sig.sort_by_key(|(sq, _)| *sq as u8);
    sig
}

fn board_signature_from_pos(pos: &Chess) -> Vec<(Square, Piece)> {
    let mut sig: Vec<(Square, Piece)> = pos.board().iter().collect();
    sig.sort_by_key(|(sq, _)| *sq as u8);
    sig
}

fn is_standard_starting_board(pieces: &[ParsedPiece]) -> bool {
    if pieces.len() != 32 {
        return false;
    }
    board_signature(pieces) == board_signature_from_pos(&Chess::default())
}

fn match_game_over_text(raw: &str) -> Option<&'static str> {
    let folded = turkish_ascii_fold(raw);
    const PHRASES: &[&str] = &[
        "kazandin",
        "kaybettin",
        "berabere",
        "sah mat",
        "you won",
        "you lost",
        "checkmate",
        "stalemate",
        "oyun incelemesi",
        "game review",
        "yeni oyun",
        "rematch",
    ];
    for phrase in PHRASES {
        if folded.contains(phrase) {
            return Some(phrase);
        }
    }
    for tok in folded.split(|c: char| !c.is_ascii_alphanumeric()) {
        if tok == "pat" {
            return Some("pat");
        }
        if tok == "draw" {
            return Some("draw");
        }
    }
    None
}

/// Scans UI XML nodes (excluding `com.rustdive.app`) for Chess.com / Lichess game-over markers.
pub fn detect_game_over_marker(xml: &str) -> Option<&'static str> {
    let start = xml
        .find("<hierarchy")
        .or_else(|| xml.find("<?xml"))
        .or_else(|| xml.find('<'))?;
    let mut reader = Reader::from_str(&xml[start..]);
    reader.config_mut().trim_text(true);

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                if e.name().as_ref() != b"node" {
                    continue;
                }
                let mut pkg = String::new();
                let mut text = String::new();
                let mut desc = String::new();
                for attr in e.attributes().flatten() {
                    let Ok(val) = attr.unescape_value() else {
                        continue;
                    };
                    match attr.key.as_ref() {
                        b"package" => pkg = val.into_owned(),
                        b"text" => text = val.into_owned(),
                        b"content-desc" => desc = val.into_owned(),
                        _ => {}
                    }
                }
                if pkg == OWN_PACKAGE_NAME {
                    continue;
                }
                if !text.trim().is_empty() {
                    if let Some(m) = match_game_over_text(&text) {
                        return Some(m);
                    }
                }
                if !desc.trim().is_empty() {
                    if let Some(m) = match_game_over_text(&desc) {
                        return Some(m);
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    None
}

#[derive(Debug, Default)]
struct ParsedXmlBoard {
    bounds: Option<(i32, i32, i32, i32)>,
    pieces: Vec<ParsedPiece>,
}

fn unicode_glyph_to_piece(ch: char) -> Option<Piece> {
    match ch {
        '♙' => Some(Piece { color: Color::White, role: Role::Pawn }),
        '♘' => Some(Piece { color: Color::White, role: Role::Knight }),
        '♗' => Some(Piece { color: Color::White, role: Role::Bishop }),
        '♖' => Some(Piece { color: Color::White, role: Role::Rook }),
        '♕' => Some(Piece { color: Color::White, role: Role::Queen }),
        '♔' => Some(Piece { color: Color::White, role: Role::King }),
        '♟' => Some(Piece { color: Color::Black, role: Role::Pawn }),
        '♞' => Some(Piece { color: Color::Black, role: Role::Knight }),
        '♝' => Some(Piece { color: Color::Black, role: Role::Bishop }),
        '♜' => Some(Piece { color: Color::Black, role: Role::Rook }),
        '♛' => Some(Piece { color: Color::Black, role: Role::Queen }),
        '♚' => Some(Piece { color: Color::Black, role: Role::King }),
        _ => None,
    }
}

fn parse_piece_node_label(label: &str) -> Option<(Square, Piece)> {
    // 1. Unicode chess glyph + square (e.g. "♟ e7" or "e7 ♟")
    if let Some(glyph_piece) = label.chars().find_map(unicode_glyph_to_piece) {
        for tok in label
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|t| t.len() == 2)
        {
            if let Ok(sq) = Square::from_ascii(tok.to_ascii_lowercase().as_bytes()) {
                return Some((sq, glyph_piece));
            }
        }
    }

    let f = turkish_ascii_fold(label);
    let tokens: Vec<&str> = f
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.len() < 2 {
        return None;
    }

    // 2. Compact notation e.g. "wP e2" or "bK e8"
    if tokens.len() == 2 && tokens[0].len() == 2 {
        let orig_tokens: Vec<&str> = label
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|t| !t.is_empty())
            .collect();
        if orig_tokens.len() == 2 && orig_tokens[0].len() == 2 {
            let mut cs = orig_tokens[0].chars();
            let color_ch = cs.next()?;
            let role_ch = cs.next()?;
            let color = match color_ch {
                'w' | 'W' => Color::White,
                'b' | 'B' => Color::Black,
                _ => return None,
            };
            let role = match role_ch.to_ascii_uppercase() {
                'P' => Role::Pawn,
                'N' => Role::Knight,
                'B' => Role::Bishop,
                'R' => Role::Rook,
                'Q' => Role::Queen,
                'K' => Role::King,
                _ => return None,
            };
            let sq = Square::from_ascii(orig_tokens[1].to_ascii_lowercase().as_bytes()).ok()?;
            return Some((sq, Piece { color, role }));
        }
    }

    // Guard against English preposition "at" (e.g. "Black Pawn at e7") colliding with Turkish "at" (Knight).
    let is_english_label = tokens.iter().any(|t| {
        matches!(
            *t,
            "white" | "black" | "pawn" | "knight" | "bishop" | "rook" | "queen" | "king"
        )
    });

    let mut color = None;
    let mut role = None;
    let mut square = None;

    for tok in tokens {
        if color.is_none() {
            color = match tok {
                "white" | "beyaz" | "ak" => Some(Color::White),
                "black" | "siyah" | "kara" => Some(Color::Black),
                _ => None,
            };
            if color.is_some() {
                continue;
            }
        }
        if role.is_none() {
            role = match tok {
                "pawn" | "piyon" => Some(Role::Pawn),
                "knight" => Some(Role::Knight),
                "at" if !is_english_label => Some(Role::Knight),
                "bishop" | "fil" => Some(Role::Bishop),
                "rook" | "kale" => Some(Role::Rook),
                "queen" | "vezir" => Some(Role::Queen),
                "king" | "sah" => Some(Role::King),
                _ => None,
            };
            if role.is_some() {
                continue;
            }
        }
        if square.is_none() && tok.len() == 2 {
            if let Ok(sq) = Square::from_ascii(tok.as_bytes()) {
                square = Some(sq);
            }
        }
    }

    Some((
        square?,
        Piece {
            color: color?,
            role: role?,
        },
    ))
}

fn inspect_xml_node(
    e: &BytesStart<'_>,
    best_named: &mut Option<((i32, i32, i32, i32), i64)>,
    best_square: &mut Option<((i32, i32, i32, i32), i64)>,
    pieces: &mut Vec<ParsedPiece>,
) {
    let mut pkg = String::new();
    let mut class = String::new();
    let mut rid = String::new();
    let mut desc = String::new();
    let mut text = String::new();
    let mut bounds: Option<(i32, i32, i32, i32)> = None;

    for attr in e.attributes().flatten() {
        let val = match attr.unescape_value() {
            Ok(v) => v.into_owned(),
            Err(_) => continue,
        };
        match attr.key.as_ref() {
            b"package" => pkg = val,
            b"class" => class = val,
            b"resource-id" => rid = val,
            b"content-desc" => desc = val,
            b"text" => text = val,
            b"bounds" => bounds = parse_rect_bounds(&val),
            _ => {}
        }
    }

    if pkg == OWN_PACKAGE_NAME {
        return;
    }

    let Some(b @ (x1, y1, x2, y2)) = bounds else {
        return;
    };
    let w = (x2 - x1) as f64;
    let h = (y2 - y1) as f64;
    let area = (x2 - x1) as i64 * (y2 - y1) as i64;
    let ratio = if h > 0.0 { w / h } else { 0.0 };
    let is_near_square = (0.85..=1.15).contains(&ratio);

    let meta_low = format!("{rid} {desc} {class}").to_ascii_lowercase();
    if meta_low.contains("board") && w >= 300.0 && is_near_square {
        if best_named.map_or(true, |(_, prev_area)| area > prev_area) {
            *best_named = Some((b, area));
        }
    } else if w >= 400.0 && is_near_square {
        if best_square.map_or(true, |(_, prev_area)| area > prev_area) {
            *best_square = Some((b, area));
        }
    }

    let parsed_piece = (!desc.trim().is_empty())
        .then(|| parse_piece_node_label(desc.trim()))
        .flatten()
        .or_else(|| {
            (!text.trim().is_empty())
                .then(|| parse_piece_node_label(text.trim()))
                .flatten()
        });

    if let Some((sq, piece)) = parsed_piece {
        if !pieces.iter().any(|existing| existing.sq == sq) {
            pieces.push(ParsedPiece { sq, piece, rect: b });
        }
    }
}

fn parse_board_from_xml(xml: &str) -> ParsedXmlBoard {
    let start = xml
        .find("<hierarchy")
        .or_else(|| xml.find("<?xml"))
        .or_else(|| xml.find('<'));
    let Some(start_idx) = start else {
        return ParsedXmlBoard::default();
    };
    let mut reader = Reader::from_str(&xml[start_idx..]);
    reader.config_mut().trim_text(true);

    let mut best_named: Option<((i32, i32, i32, i32), i64)> = None;
    let mut best_square: Option<((i32, i32, i32, i32), i64)> = None;
    let mut pieces = Vec::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                if e.name().as_ref() == b"node" {
                    inspect_xml_node(e, &mut best_named, &mut best_square, &mut pieces);
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    ParsedXmlBoard {
        bounds: best_named.or(best_square).map(|(b, _)| b),
        pieces,
    }
}

/// Detects whether Black is at the bottom of the screen using rank-vs-Y covariance.
/// Works accurately in opening, middlegame, and endgame (even with only 2 pieces on different ranks).
fn detect_black_at_bottom(pieces: &[ParsedPiece]) -> bool {
    if pieces.len() >= 2 {
        let n = pieces.len() as f64;
        let avg_r = pieces
            .iter()
            .map(|p| p.sq.rank() as i32 as f64)
            .sum::<f64>()
            / n;
        let avg_y = pieces.iter().map(|p| p.center_y() as f64).sum::<f64>() / n;
        let cov: f64 = pieces
            .iter()
            .map(|p| {
                let dr = (p.sq.rank() as i32 as f64) - avg_r;
                let dy = (p.center_y() as f64) - avg_y;
                dr * dy
            })
            .sum();
        if cov.abs() > 1e-3 {
            // Rank 8 (7) has larger Y (bottom of screen) when Black is at bottom => cov > 0.
            return cov > 0.0;
        }
    }

    let mut white_y_sum = 0i64;
    let mut white_n = 0i64;
    let mut black_y_sum = 0i64;
    let mut black_n = 0i64;
    for p in pieces {
        let cy = p.center_y() as i64;
        match p.piece.color {
            Color::White => {
                white_y_sum += cy;
                white_n += 1;
            }
            Color::Black => {
                black_y_sum += cy;
                black_n += 1;
            }
        }
    }
    if white_n > 0 && black_n > 0 {
        return (black_y_sum as f64 / black_n as f64) > (white_y_sum as f64 / white_n as f64);
    }
    false
}

/// Reconstructs exact 8x8 board bounds from individual piece node rects when no container
/// board node is exposed in the UI XML.
fn reconstruct_bounds_from_pieces(
    pieces: &[ParsedPiece],
    black_at_bottom: bool,
) -> Option<(i32, i32, i32, i32)> {
    let valid: Vec<&ParsedPiece> = pieces
        .iter()
        .filter(|p| {
            let w = p.rect.2 - p.rect.0;
            let h = p.rect.3 - p.rect.1;
            w >= 20 && h >= 20 && (w as f64 / h as f64) >= 0.7 && (w as f64 / h as f64) <= 1.4
        })
        .collect();
    if valid.is_empty() {
        return None;
    }

    let n = valid.len() as f64;
    let tile_w = valid.iter().map(|p| (p.rect.2 - p.rect.0) as f64).sum::<f64>() / n;
    let tile_h = valid.iter().map(|p| (p.rect.3 - p.rect.1) as f64).sum::<f64>() / n;
    if tile_w < 20.0 || tile_h < 20.0 {
        return None;
    }

    let mut left_sum = 0.0f64;
    let mut top_sum = 0.0f64;
    for p in &valid {
        let file_idx = p.sq.file() as i32;
        let rank_idx = p.sq.rank() as i32;
        let (col, row) = if black_at_bottom {
            (7 - file_idx, rank_idx)
        } else {
            (file_idx, 7 - rank_idx)
        };
        left_sum += (p.rect.0 as f64) - (col as f64) * tile_w;
        top_sum += (p.rect.1 as f64) - (row as f64) * tile_h;
    }

    let left = (left_sum / n).round() as i32;
    let top = (top_sum / n).round() as i32;
    let right = left + (tile_w * 8.0).round() as i32;
    let bottom = top + (tile_h * 8.0).round() as i32;
    if right > left && bottom > top {
        Some((left, top, right, bottom))
    } else {
        None
    }
}

fn infer_castling_rights(board: &Board) -> String {
    let mut s = String::with_capacity(4);
    if board.piece_at(Square::E1) == Some(Piece { color: Color::White, role: Role::King }) {
        if board.piece_at(Square::H1) == Some(Piece { color: Color::White, role: Role::Rook }) {
            s.push('K');
        }
        if board.piece_at(Square::A1) == Some(Piece { color: Color::White, role: Role::Rook }) {
            s.push('Q');
        }
    }
    if board.piece_at(Square::E8) == Some(Piece { color: Color::Black, role: Role::King }) {
        if board.piece_at(Square::H8) == Some(Piece { color: Color::Black, role: Role::Rook }) {
            s.push('k');
        }
        if board.piece_at(Square::A8) == Some(Piece { color: Color::Black, role: Role::Rook }) {
            s.push('q');
        }
    }
    if s.is_empty() {
        "-".to_string()
    } else {
        s
    }
}

fn board_to_fen(board: &Board, turn: Color, castling: &str) -> String {
    let mut out = String::with_capacity(80);
    for r in (0..8).rev() {
        let rank = RANKS[r];
        let mut empty = 0u8;
        for f in 0..8 {
            let sq = Square::from_coords(FILES[f], rank);
            if let Some(piece) = board.piece_at(sq) {
                if empty > 0 {
                    out.push((b'0' + empty) as char);
                    empty = 0;
                }
                let ch = match piece.role {
                    Role::Pawn => 'p',
                    Role::Knight => 'n',
                    Role::Bishop => 'b',
                    Role::Rook => 'r',
                    Role::Queen => 'q',
                    Role::King => 'k',
                };
                out.push(if piece.color == Color::White {
                    ch.to_ascii_uppercase()
                } else {
                    ch
                });
            } else {
                empty += 1;
            }
        }
        if empty > 0 {
            out.push((b'0' + empty) as char);
        }
        if r > 0 {
            out.push('/');
        }
    }
    let turn_ch = if turn == Color::White { 'w' } else { 'b' };
    format!("{out} {turn_ch} {castling} - 0 1")
}

#[derive(Debug)]
enum PositionBuildError {
    OpponentInCheck,
    Invalid(String),
}

fn build_position_from_pieces_checked(
    pieces: &[ParsedPiece],
    turn: Color,
) -> Result<Chess, PositionBuildError> {
    if pieces.len() < 2 {
        return Err(PositionBuildError::Invalid("Yetersiz taş bilgisi.".to_string()));
    }
    let mut board = Board::empty();
    for p in pieces {
        board.set_piece_at(p.sq, p.piece);
    }
    let castling = infer_castling_rights(&board);
    let fen = board_to_fen(&board, turn, &castling);
    match parse_fen_position(&fen) {
        Ok(pos) => Ok(pos),
        Err(e) => {
            // Check whether the opponent is currently in check (meaning it is still opponent's turn!).
            let opp_fen = board_to_fen(&board, !turn, &castling);
            if let Ok(opp_pos) = parse_fen_position(&opp_fen) {
                if opp_pos.is_check() {
                    return Err(PositionBuildError::OpponentInCheck);
                }
            }
            Err(PositionBuildError::Invalid(format!(
                "XML tahta pozisyonu geçersiz: {e}"
            )))
        }
    }
}

#[cfg(test)]
fn build_position_from_pieces(pieces: &[ParsedPiece], turn: Color) -> Result<Chess, String> {
    build_position_from_pieces_checked(pieces, turn).map_err(|e| match e {
        PositionBuildError::OpponentInCheck => "Rakip şah altında.".to_string(),
        PositionBuildError::Invalid(s) => s,
    })
}

/// Computes the best move for the `compute_chess_move` agent tool and optionally returns
/// exact tap pixel coordinates when board `bounds` (`"[x1,y1][x2,y2]"`) are supplied.
pub fn compute_move_for_tool(
    fen: &str,
    bounds: Option<&str>,
    black_at_bottom: bool,
) -> Result<String, String> {
    compute_move_for_tool_with_stockfish(fen, bounds, black_at_bottom, None)
}

pub fn compute_move_for_tool_with_stockfish(
    fen: &str,
    bounds: Option<&str>,
    black_at_bottom: bool,
    stockfish_path: Option<&str>,
) -> Result<String, String> {
    let pos = parse_fen_position(fen)?;
    let bm = if let Some(sf_path) = stockfish_path.map(str::trim).filter(|s| !s.is_empty()) {
        let cfg = StockfishConfig {
            threads: 2,
            hash_mb: 32,
            move_overhead_ms: 20,
            default_movetime_ms: DEFAULT_STOCKFISH_MOVETIME_MS,
            init_timeout: Duration::from_secs(3),
            extra_search_grace: Duration::from_millis(1_200),
        };
        StockfishUci::spawn(sf_path, cfg)
            .and_then(|mut sf| search_with_stockfish(&mut sf, &pos, DEFAULT_STOCKFISH_MOVETIME_MS))
            .or_else(|_| {
                find_best_move(
                    &pos,
                    DEFAULT_SEARCH_DEPTH,
                    Duration::from_millis(DEFAULT_SEARCH_BUDGET_MS),
                )
            })?
    } else {
        find_best_move(
            &pos,
            DEFAULT_SEARCH_DEPTH,
            Duration::from_millis(DEFAULT_SEARCH_BUDGET_MS),
        )?
    };
    let score_str = format_score(&bm);

    if let Some(b_str) = bounds.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(rect) = parse_rect_bounds(b_str) {
            let (fx, fy) = square_to_screen_xy(rect, bm.from, black_at_bottom);
            let (tx, ty) = square_to_screen_xy(rect, bm.to, black_at_bottom);
            return Ok(format!(
                "En iyi hamle: {} ({}) | skor {} | [{} d{}] | tap_from=({fx},{fy}) -> tap_to=({tx},{ty})",
                bm.san, bm.uci, score_str, bm.engine, bm.depth
            ));
        }
    }

    Ok(format!(
        "En iyi hamle: {} ({}) | skor {} | [{} d{}]",
        bm.san, bm.uci, score_str, bm.engine, bm.depth
    ))
}

fn is_suggest_only(command: &str) -> bool {
    let f = turkish_ascii_fold(&normalize_command(command));
    f.contains("oner") || f.contains("suggest") || f.contains("ne oynayayim")
}

fn command_turn_hint(command: &str) -> Option<Color> {
    let f = turkish_ascii_fold(&normalize_command(command));
    if f.contains("siyah") || f.contains("black") {
        Some(Color::Black)
    } else if f.contains("beyaz") || f.contains("white") {
        Some(Color::White)
    } else {
        None
    }
}

fn has_excluded_install_words(folded: &str) -> bool {
    folded.contains("indir")
        || folded.contains("yukle")
        || folded.contains("play store")
        || folded.contains("google play")
}

fn has_ui_button_words(folded: &str) -> bool {
    folded.contains("buton")
        || folded.contains("dugme")
        || folded.contains("tikla")
        || folded.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| t == "bas")
}

/// Returns true only for explicit autonomous full-match commands.
pub fn is_autoplay_command(command: &str) -> bool {
    let f = turkish_ascii_fold(&normalize_command(command));
    if has_excluded_install_words(&f) || has_ui_button_words(&f) {
        return false;
    }
    const AUTOPLAY_TRIGGERS: &[&str] = &[
        "satranc oyna",
        "satranci oyna",
        "maci oyna",
        "benim yerime oyna",
        "otomatik oyna",
        "oyunu oyna",
        "play chess",
        "auto play chess",
    ];
    AUTOPLAY_TRIGGERS.iter().any(|t| f.contains(t))
}

pub struct ChessSkill {
    stockfish_path: Option<String>,
    stockfish_movetime_ms: u64,
    search_depth: u8,
    search_budget: Duration,
    tap_delay_ms: u64,
    post_move_settle_ms: u64,
    opponent_poll_ms: u64,
    opponent_settle_ms: u64,
    opponent_timeout: Duration,
    max_autoplay_moves: u32,
}

impl ChessSkill {
    pub fn new() -> Self {
        Self::with_stockfish_path(None)
    }

    pub fn with_stockfish_path(stockfish_path: Option<String>) -> Self {
        Self {
            stockfish_path: stockfish_path.filter(|p| !p.trim().is_empty()),
            stockfish_movetime_ms: DEFAULT_STOCKFISH_MOVETIME_MS,
            search_depth: DEFAULT_SEARCH_DEPTH,
            search_budget: Duration::from_millis(DEFAULT_SEARCH_BUDGET_MS),
            tap_delay_ms: 45,
            post_move_settle_ms: 160,
            opponent_poll_ms: 90,
            opponent_settle_ms: 0,
            opponent_timeout: Duration::from_secs(90),
            max_autoplay_moves: 200,
        }
    }

    #[cfg(test)]
    pub fn with_timings(
        search_depth: u8,
        search_budget: Duration,
        tap_delay_ms: u64,
        post_move_settle_ms: u64,
        opponent_poll_ms: u64,
        opponent_settle_ms: u64,
        opponent_timeout: Duration,
    ) -> Self {
        Self {
            stockfish_path: None,
            stockfish_movetime_ms: DEFAULT_STOCKFISH_MOVETIME_MS,
            search_depth,
            search_budget,
            tap_delay_ms,
            post_move_settle_ms,
            opponent_poll_ms,
            opponent_settle_ms,
            opponent_timeout,
            max_autoplay_moves: 200,
        }
    }

    fn spawn_stockfish(&self) -> Option<StockfishUci> {
        let path = self.stockfish_path.as_deref()?.trim();
        if path.is_empty() {
            return None;
        }
        let cfg = StockfishConfig {
            threads: 2,
            hash_mb: 32,
            move_overhead_ms: 20,
            default_movetime_ms: self.stockfish_movetime_ms,
            init_timeout: Duration::from_secs(3),
            extra_search_grace: Duration::from_millis(1_200),
        };
        StockfishUci::spawn(path, cfg).ok()
    }

    fn compute_best_move(
        &self,
        pos: &Chess,
        sf_session: &mut Option<StockfishUci>,
        seen_hashes: &HashMap<u64, u8>,
    ) -> Result<BestMove, String> {
        if let Some(sf) = sf_session.as_mut() {
            match search_with_stockfish(sf, pos, self.stockfish_movetime_ms) {
                Ok(bm) => return Ok(bm),
                Err(_) => {
                    *sf_session = None;
                }
            }
        }
        find_best_move_with_history(pos, self.search_depth, self.search_budget, seen_hashes)
    }

    fn execute_move_taps(
        &self,
        bounds: (i32, i32, i32, i32),
        bm: &BestMove,
        black_at_bottom: bool,
        cancel: &CancelHandle,
        executor: &dyn DeviceExecutor,
    ) -> Result<bool, String> {
        let (fx, fy) = square_to_screen_xy(bounds, bm.from, black_at_bottom);
        let (tx, ty) = square_to_screen_xy(bounds, bm.to, black_at_bottom);
        executor.tap(fx, fy)?;
        if sleep_cancellable_blocking(cancel, self.tap_delay_ms) {
            return Ok(false);
        }
        executor.tap(tx, ty)?;
        if bm.promotion.is_some() {
            if sleep_cancellable_blocking(cancel, self.tap_delay_ms) {
                return Ok(false);
            }
            executor.tap(tx, ty)?;
        }
        Ok(true)
    }

    fn is_still_chess_foreground(executor: &dyn DeviceExecutor) -> bool {
        match executor.get_foreground_app() {
            Ok(fg) => {
                let t = fg.trim();
                if t.is_empty() || t == "bilinmiyor" {
                    true
                } else {
                    is_chess_foreground(t)
                }
            }
            Err(_) => true,
        }
    }

    fn wait_for_board_change(
        &self,
        current_sig: &[(Square, Piece)],
        moves_played: u32,
        status_msg: &str,
        cancel: &CancelHandle,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> Result<(String, ParsedXmlBoard), String> {
        let wait_start = Instant::now();
        while wait_start.elapsed() < self.opponent_timeout {
            if cancel.is_cancelled() {
                return Err(format!(
                    "Otonom satranç durduruldu ({moves_played} hamle oynandı)."
                ));
            }
            callback.on_status(moves_played, "chess", status_msg);
            if sleep_cancellable_blocking(cancel, self.opponent_poll_ms) {
                return Err(format!(
                    "Otonom satranç durduruldu ({moves_played} hamle oynandı)."
                ));
            }
            let Ok(poll_xml) = executor.dump_ui_xml() else {
                continue;
            };
            if !xml_contains_chess_package(&poll_xml) && !Self::is_still_chess_foreground(executor)
            {
                return Err(format!(
                    "Satranç uygulamasından çıkıldı ({moves_played} hamle oynandı)."
                ));
            }
            if detect_game_over_marker(&poll_xml).is_some() {
                return Err(format!("Maç bitti ({moves_played} hamle oynandı)."));
            }
            let poll_parsed = parse_board_from_xml(&poll_xml);
            let poll_sig = board_signature(&poll_parsed.pieces);
            if !poll_sig.is_empty() && poll_sig != current_sig {
                return Ok((poll_xml, poll_parsed));
            }
        }
        Err(format!(
            "Rakip hamlesi zaman aşımına uğradı ({moves_played} hamle oynandı)."
        ))
    }

    fn execute_autoplay(
        &self,
        command: &str,
        initial_xml: &str,
        initial_parsed: ParsedXmlBoard,
        cancel: &CancelHandle,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        let black_at_bottom = detect_black_at_bottom(&initial_parsed.pieces);
        let locked_bounds = match initial_parsed
            .bounds
            .or_else(|| reconstruct_bounds_from_pieces(&initial_parsed.pieces, black_at_bottom))
        {
            Some(b) => b,
            None => {
                return SkillOutcome::PassToLlm(Some(
                    "Satranç tahtası sınırları bulunamadı. Mevcut oyunu kapatmadan take_screenshot ile devam et."
                        .to_string(),
                ));
            }
        };
        let my_color = command_turn_hint(command).unwrap_or(if black_at_bottom {
            Color::Black
        } else {
            Color::White
        });

        let mut moves_played: u32 = 0;
        let mut parse_retries: u32 = 0;
        let mut seen_hashes: HashMap<u64, u8> = HashMap::new();
        let mut sf_session = self.spawn_stockfish();
        let mut pending_xml: Option<(String, ParsedXmlBoard)> =
            Some((initial_xml.to_string(), initial_parsed));

        if !Self::is_still_chess_foreground(executor) {
            return SkillOutcome::Handled(
                "Satranç uygulamasından çıkıldı (0 hamle oynandı).".to_string(),
            );
        }

        while moves_played < self.max_autoplay_moves {
            if cancel.is_cancelled() {
                return SkillOutcome::Handled(format!(
                    "Otonom satranç durduruldu ({moves_played} hamle oynandı)."
                ));
            }

            let (xml, parsed) = if let Some(pair) = pending_xml.take() {
                pair
            } else {
                match executor.dump_ui_xml() {
                    Ok(x) => {
                        let p = parse_board_from_xml(&x);
                        (x, p)
                    }
                    Err(_) => {
                        parse_retries += 1;
                        if parse_retries >= 3 {
                            return SkillOutcome::Handled(format!(
                                "Tahta okunamadı, otonom maç durduruldu ({moves_played} hamle oynandı)."
                            ));
                        }
                        if sleep_cancellable_blocking(cancel, self.opponent_poll_ms) {
                            return SkillOutcome::Handled(format!(
                                "Otonom satranç durduruldu ({moves_played} hamle oynandı)."
                            ));
                        }
                        continue;
                    }
                }
            };

            if !xml_contains_chess_package(&xml) && !Self::is_still_chess_foreground(executor) {
                return SkillOutcome::Handled(format!(
                    "Satranç uygulamasından çıkıldı ({moves_played} hamle oynandı)."
                ));
            }

            if detect_game_over_marker(&xml).is_some() {
                return SkillOutcome::Handled(format!(
                    "Maç bitti ({moves_played} hamle oynandı)."
                ));
            }

            // When playing Black from the exact standard 32-piece starting position, White moves first!
            if my_color == Color::Black
                && moves_played == 0
                && is_standard_starting_board(&parsed.pieces)
            {
                let start_sig = board_signature(&parsed.pieces);
                match self.wait_for_board_change(
                    &start_sig,
                    moves_played,
                    "Beyazın ilk hamlesi bekleniyor...",
                    cancel,
                    executor,
                    callback,
                ) {
                    Ok(next_pair) => {
                        pending_xml = Some(next_pair);
                        continue;
                    }
                    Err(msg) => return SkillOutcome::Handled(msg),
                }
            }

            let pos = match build_position_from_pieces_checked(&parsed.pieces, my_color) {
                Ok(p) => {
                    parse_retries = 0;
                    p
                }
                Err(PositionBuildError::OpponentInCheck) => {
                    // Opponent is currently in check, so it is still opponent's turn — wait cleanly.
                    let cur_sig = board_signature(&parsed.pieces);
                    match self.wait_for_board_change(
                        &cur_sig,
                        moves_played,
                        "Rakip şah altında, hamlesi bekleniyor...",
                        cancel,
                        executor,
                        callback,
                    ) {
                        Ok(next_pair) => {
                            pending_xml = Some(next_pair);
                            continue;
                        }
                        Err(msg) => return SkillOutcome::Handled(msg),
                    }
                }
                Err(PositionBuildError::Invalid(_)) => {
                    parse_retries += 1;
                    if parse_retries >= 3 {
                        return SkillOutcome::Handled(format!(
                            "Tahta pozisyonu okunamadı, maç sonlandırıldı ({moves_played} hamle oynandı)."
                        ));
                    }
                    if sleep_cancellable_blocking(cancel, self.opponent_poll_ms) {
                        return SkillOutcome::Handled(format!(
                            "Otonom satranç durduruldu ({moves_played} hamle oynandı)."
                        ));
                    }
                    continue;
                }
            };

            if pos.legal_moves().is_empty() {
                return SkillOutcome::Handled(format!(
                    "Maç bitti ({moves_played} hamle oynandı)."
                ));
            }

            *seen_hashes.entry(board_only_hash(&pos)).or_insert(0) += 1;

            let bm = match self.compute_best_move(&pos, &mut sf_session, &seen_hashes) {
                Ok(m) => m,
                Err(_) => {
                    return SkillOutcome::Handled(format!(
                        "Maç bitti ({moves_played} hamle oynandı)."
                    ));
                }
            };

            let pre_sig = board_signature(&parsed.pieces);
            let mut expected_after_sig = Vec::new();
            if let Some(m) = pos
                .legal_moves()
                .into_iter()
                .find(|m| UciMove::from_standard(*m).to_string() == bm.uci)
            {
                let mut next = pos.clone();
                next.play_unchecked(m);
                *seen_hashes.entry(board_only_hash(&next)).or_insert(0) += 1;
                expected_after_sig = board_signature_from_pos(&next);
            }

            callback.on_status(
                moves_played + 1,
                "chess",
                &format!(
                    "Hamle {}: {} ({}) [{} d{}]",
                    moves_played + 1,
                    bm.san,
                    format_score(&bm),
                    bm.engine,
                    bm.depth
                ),
            );

            match self.execute_move_taps(locked_bounds, &bm, black_at_bottom, cancel, executor) {
                Ok(true) => {}
                Ok(false) => {
                    return SkillOutcome::Handled(format!(
                        "Otonom satranç durduruldu ({moves_played} hamle oynandı)."
                    ));
                }
                Err(_) => {
                    return SkillOutcome::Handled(format!(
                        "Dokunma hatası nedeniyle maç durduruldu ({moves_played} hamle oynandı)."
                    ));
                }
            }

            moves_played += 1;

            if bm.ends_game {
                let _ = sleep_cancellable_blocking(cancel, self.post_move_settle_ms);
                return SkillOutcome::Handled(format!(
                    "Maç bitti ({moves_played} hamle oynandı)."
                ));
            }

            if sleep_cancellable_blocking(cancel, self.post_move_settle_ms) {
                return SkillOutcome::Handled(format!(
                    "Otonom satranç durduruldu ({moves_played} hamle oynandı)."
                ));
            }

            let wait_start = Instant::now();
            let mut opponent_moved = false;
            let mut first_poll = true;
            let mut stuck_pre_polls: u32 = 0;

            while wait_start.elapsed() < self.opponent_timeout {
                if cancel.is_cancelled() {
                    return SkillOutcome::Handled(format!(
                        "Otonom satranç durduruldu ({moves_played} hamle oynandı)."
                    ));
                }
                if !first_poll {
                    callback.on_status(moves_played, "chess", "Rakip hamlesi bekleniyor...");
                    if sleep_cancellable_blocking(cancel, self.opponent_poll_ms) {
                        return SkillOutcome::Handled(format!(
                            "Otonom satranç durduruldu ({moves_played} hamle oynandı)."
                        ));
                    }
                }
                first_poll = false;

                let Ok(poll_xml) = executor.dump_ui_xml() else {
                    continue;
                };
                if !xml_contains_chess_package(&poll_xml)
                    && !Self::is_still_chess_foreground(executor)
                {
                    return SkillOutcome::Handled(format!(
                        "Satranç uygulamasından çıkıldı ({moves_played} hamle oynandı)."
                    ));
                }
                if detect_game_over_marker(&poll_xml).is_some() {
                    return SkillOutcome::Handled(format!(
                        "Maç bitti ({moves_played} hamle oynandı)."
                    ));
                }

                let poll_parsed = parse_board_from_xml(&poll_xml);
                let poll_sig = board_signature(&poll_parsed.pieces);
                if poll_sig.is_empty() {
                    continue;
                }

                if poll_sig == pre_sig {
                    stuck_pre_polls += 1;
                    if stuck_pre_polls == 3 {
                        let _ = self.execute_move_taps(
                            locked_bounds,
                            &bm,
                            black_at_bottom,
                            cancel,
                            executor,
                        );
                    }
                    continue;
                }

                if poll_sig != expected_after_sig {
                    if self.opponent_settle_ms > 0
                        && sleep_cancellable_blocking(cancel, self.opponent_settle_ms)
                    {
                        return SkillOutcome::Handled(format!(
                            "Otonom satranç durduruldu ({moves_played} hamle oynandı)."
                        ));
                    }
                    pending_xml = Some((poll_xml, poll_parsed));
                    opponent_moved = true;
                    break;
                }
            }

            if !opponent_moved {
                return SkillOutcome::Handled(format!(
                    "Rakip hamlesi zaman aşımına uğradı ({moves_played} hamle oynandı)."
                ));
            }
        }

        SkillOutcome::Handled(format!(
            "Maç hamle sınırına ulaşıldı ({moves_played} hamle oynandı)."
        ))
    }

    fn execute_inner(
        &self,
        command: &str,
        foreground: &str,
        cancel: &CancelHandle,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        // Path 1: Direct FEN inside user command -> 0-token calculation (Stockfish 19 or Rust fallback).
        if let Some(fen) = extract_fen_from_text(command) {
            callback.on_status(0, "skill", "Satranç hamlesi hesaplanıyor...");
            let pos = match parse_fen_position(&fen) {
                Ok(p) => p,
                Err(e) => return SkillOutcome::Handled(format!("FEN hatası: {e}")),
            };
            let mut sf = self.spawn_stockfish();
            let empty = HashMap::new();
            return match self.compute_best_move(&pos, &mut sf, &empty) {
                Ok(bm) => SkillOutcome::Handled(format!(
                    "En iyi hamle: {} ({}) [{} d{}, skor {}]",
                    bm.san,
                    bm.uci,
                    bm.engine,
                    bm.depth,
                    format_score(&bm)
                )),
                Err(e) => SkillOutcome::Handled(e),
            };
        }

        // Path 2: Read board from UI XML (Chess.com / Lichess / accessible board widgets).
        callback.on_status(0, "skill", "Satranç tahtası okunuyor...");
        let xml = match executor.dump_ui_xml() {
            Ok(x) => x,
            Err(e) => {
                return SkillOutcome::PassToLlm(Some(format!(
                    "Satranç tahtası XML okunamadı ({e}). Mevcut oyunu kapatmadan take_screenshot ile FEN okuyup compute_chess_move aracını çağır; asla hamle uydurma."
                )));
            }
        };

        let parsed = parse_board_from_xml(&xml);
        let black_at_bottom = detect_black_at_bottom(&parsed.pieces);
        let resolved_bounds = parsed
            .bounds
            .or_else(|| reconstruct_bounds_from_pieces(&parsed.pieces, black_at_bottom));

        if is_autoplay_command(command) && !parsed.pieces.is_empty() && resolved_bounds.is_some() {
            return self.execute_autoplay(command, &xml, parsed, cancel, executor, callback);
        }
        if is_autoplay_command(command)
            && parsed.pieces.is_empty()
            && !is_chess_foreground(foreground)
            && resolved_bounds.is_none()
        {
            return SkillOutcome::PassToLlm(Some(
                "Aktif satranç tahtası bulunamadı; satranç uygulamasını açıp tahta ekranına geç."
                    .to_string(),
            ));
        }

        if !parsed.pieces.is_empty() {
            let turn = command_turn_hint(command).unwrap_or(if black_at_bottom {
                Color::Black
            } else {
                Color::White
            });

            if let Ok(pos) = build_position_from_pieces_checked(&parsed.pieces, turn) {
                callback.on_status(0, "skill", "En iyi hamle hesaplanıyor...");
                let mut sf = self.spawn_stockfish();
                let empty = HashMap::new();
                match self.compute_best_move(&pos, &mut sf, &empty) {
                    Ok(bm) => {
                        let score_str = format_score(&bm);
                        if let Some(bounds) = resolved_bounds {
                            if !is_suggest_only(command) {
                                callback.on_status(
                                    0,
                                    "skill",
                                    &format!("Hamle oynanıyor: {} [{}]", bm.san, bm.engine),
                                );
                                match self.execute_move_taps(
                                    bounds,
                                    &bm,
                                    black_at_bottom,
                                    cancel,
                                    executor,
                                ) {
                                    Ok(true) => {
                                        return SkillOutcome::Handled(format!(
                                            "Hamle oynandı: {} ({}) [{} d{}, skor {}]",
                                            bm.san, bm.uci, bm.engine, bm.depth, score_str
                                        ));
                                    }
                                    Ok(false) => {
                                        return SkillOutcome::PassToLlm(None);
                                    }
                                    Err(_) => {}
                                }
                            }
                        }
                        return SkillOutcome::Handled(format!(
                            "En iyi hamle: {} ({}) [{} d{}, skor {}]",
                            bm.san, bm.uci, bm.engine, bm.depth, score_str
                        ));
                    }
                    Err(e) => return SkillOutcome::Handled(e),
                }
            }
        }

        // Path 3: Canvas-rendered board -> ask LLM ONLY to read FEN via vision and call compute_chess_move.
        let bounds_note = match resolved_bounds {
            Some((x1, y1, x2, y2)) => format!("bounds=\"[{x1},{y1}][{x2},{y2}]\""),
            None => "bounds bilinmiyor (ekran görüntüsünden tahmin et)".to_string(),
        };
        SkillOutcome::PassToLlm(Some(format!(
            "Satranç tahtası Canvas üzerinde çizili (XML'de taş yok), {bounds_note}. Mevcut oyunu ASLA kapatıp yeniden açma; doğrudan take_screenshot ile tahtanın FEN'ini oku, ardından MUTLAKA compute_chess_move(fen, {bounds_note}, black) aracını çağır ve dönen koordinatlara tap_xy ile tıkla."
        )))
    }
}

impl Default for ChessSkill {
    fn default() -> Self {
        Self::new()
    }
}

impl Skill for ChessSkill {
    fn name(&self) -> &'static str {
        "chess"
    }

    fn can_handle(&self, command: &str, _foreground: &str) -> bool {
        let f = turkish_ascii_fold(&normalize_command(command));
        if has_excluded_install_words(&f) {
            return false;
        }
        if extract_fen_from_text(command).is_some() {
            return true;
        }
        if has_ui_button_words(&f) {
            return false;
        }
        if is_autoplay_command(command) {
            return true;
        }
        const SINGLE_MOVE_TRIGGERS: &[&str] = &[
            "satranc hamlesi",
            "en iyi hamle",
            "hamle yap",
            "hamle oner",
            "siradaki hamle",
            "best move",
            "chess move",
        ];
        SINGLE_MOVE_TRIGGERS.iter().any(|t| f.contains(t))
    }

    fn execute(
        &self,
        command: &str,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        self.execute_inner(command, "", &CancelHandle::new(), executor, callback)
    }

    fn execute_with_context(
        &self,
        command: &str,
        ctx: &SkillContext<'_>,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        self.execute_inner(command, ctx.foreground, ctx.cancel, executor, callback)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MockChessDevice {
        xml: Mutex<String>,
        xml_seq: Mutex<Vec<String>>,
        foreground: Mutex<String>,
        taps: Mutex<Vec<(i32, i32)>>,
        dump_count: Mutex<u32>,
    }

    impl DeviceExecutor for MockChessDevice {
        fn get_foreground_app(&self) -> Result<String, String> {
            let fg = self.foreground.lock().unwrap().clone();
            Ok(if fg.is_empty() {
                "com.chess/.MainActivity".to_string()
            } else {
                fg
            })
        }
        fn dump_ui_xml(&self) -> Result<String, String> {
            *self.dump_count.lock().unwrap() += 1;
            let mut seq = self.xml_seq.lock().unwrap();
            if !seq.is_empty() {
                return Ok(seq.remove(0));
            }
            Ok(self.xml.lock().unwrap().clone())
        }
        fn take_screenshot_png(&self) -> Result<Vec<u8>, String> {
            Ok(vec![])
        }
        fn tap(&self, x: i32, y: i32) -> Result<String, String> {
            self.taps.lock().unwrap().push((x, y));
            Ok("ok".to_string())
        }
        fn long_press(&self, _x: i32, _y: i32, _ms: u32) -> Result<String, String> {
            Ok("ok".to_string())
        }
        fn swipe(&self, _x1: i32, _y1: i32, _x2: i32, _y2: i32, _ms: u32) -> Result<String, String> {
            Ok("ok".to_string())
        }
        fn type_text(&self, _text: &str) -> Result<String, String> {
            Ok("ok".to_string())
        }
        fn press_key(&self, _keycode: i32) -> Result<String, String> {
            Ok("ok".to_string())
        }
        fn open_app(&self, _package_or_name: &str) -> Result<String, String> {
            Ok("ok".to_string())
        }
        fn run_shell(&self, _command: &str) -> Result<String, String> {
            Ok("ok".to_string())
        }
        fn ask_user(&self, _question: &str) -> Result<String, String> {
            Ok("ok".to_string())
        }
    }

    struct NoopCb;
    impl StatusCallback for NoopCb {
        fn on_status(&self, _step: u32, _phase: &str, _message: &str) {}
        fn on_finished(&self, _summary: &str) {}
        fn on_error(&self, _error: &str) {}
    }

    #[derive(Default)]
    struct RecordingCb {
        statuses: Mutex<Vec<(u32, String, String)>>,
    }
    impl StatusCallback for RecordingCb {
        fn on_status(&self, step: u32, phase: &str, message: &str) {
            self.statuses
                .lock()
                .unwrap()
                .push((step, phase.to_string(), message.to_string()));
        }
        fn on_finished(&self, _summary: &str) {}
        fn on_error(&self, _error: &str) {}
    }

    fn board_to_xml(b: &Board, black_at_bottom: bool, extra_node: &str) -> String {
        let mut s = String::from(
            r#"<hierarchy><node package="com.chess" resource-id="com.chess:id/chess_board" bounds="[0,200][800,1000]">"#,
        );
        for (sq, piece) in b.iter() {
            let color_s = if piece.color == Color::White { "White" } else { "Black" };
            let role_s = match piece.role {
                Role::Pawn => "Pawn",
                Role::Knight => "Knight",
                Role::Bishop => "Bishop",
                Role::Rook => "Rook",
                Role::Queen => "Queen",
                Role::King => "King",
            };
            let (x, y) = square_to_screen_xy((0, 200, 800, 1000), sq, black_at_bottom);
            s.push_str(&format!(
                r#"<node package="com.chess" content-desc="{color_s} {role_s} {sq}" bounds="[{},{}][{},{}]" />"#,
                x - 50,
                y - 50,
                x + 50,
                y + 50
            ));
        }
        s.push_str(extra_node);
        s.push_str("</node></hierarchy>");
        s
    }

    #[test]
    fn starting_position_returns_legal_move_zero_tokens() {
        let skill = ChessSkill::new();
        let dev = MockChessDevice::default();
        let fen = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        let cmd = format!("en iyi hamle {fen}");
        assert!(skill.can_handle(&cmd, "com.android.launcher3"));
        let out = skill.execute(&cmd, &dev, &NoopCb);
        match out {
            SkillOutcome::Handled(s) => assert!(s.starts_with("En iyi hamle:"), "got: {s}"),
            other => panic!("expected Handled, got {other:?}"),
        }
        assert!(dev.taps.lock().unwrap().is_empty());
    }

    #[test]
    fn piece_parser_handles_english_at_preposition_turkish_and_unicode() {
        assert_eq!(
            parse_piece_node_label("Black Pawn at e7"),
            Some((Square::E7, Piece { color: Color::Black, role: Role::Pawn }))
        );
        assert_eq!(
            parse_piece_node_label("Siyah At g8"),
            Some((Square::G8, Piece { color: Color::Black, role: Role::Knight }))
        );
        assert_eq!(
            parse_piece_node_label("♟ e7"),
            Some((Square::E7, Piece { color: Color::Black, role: Role::Pawn }))
        );
    }

    #[test]
    fn black_orientation_and_bounds_reconstruction_work_without_container() {
        let xml_no_board_container = r#"<hierarchy>
            <node package="com.chess" content-desc="Black King g8" bounds="[100,900][200,1000]" />
            <node package="com.chess" content-desc="Black Rook h8" bounds="[0,900][100,1000]" />
            <node package="com.chess" content-desc="White King g1" bounds="[100,200][200,300]" />
        </hierarchy>"#;
        let parsed = parse_board_from_xml(xml_no_board_container);
        assert!(parsed.bounds.is_none());
        let black_bottom = detect_black_at_bottom(&parsed.pieces);
        assert!(black_bottom, "rank-vs-Y covariance must detect Black at bottom");
        let reconstructed = reconstruct_bounds_from_pieces(&parsed.pieces, black_bottom).unwrap();
        assert_eq!(reconstructed, (0, 200, 800, 1000));
    }

    #[test]
    fn black_autoplay_waits_for_white_first_move_then_replies() {
        let start_pos = Chess::default();
        let start_xml_black = board_to_xml(start_pos.board(), true, "");

        // White plays e2-e4
        let mut after_e4 = start_pos.clone();
        let e4 = after_e4
            .legal_moves()
            .into_iter()
            .find(|m| UciMove::from_standard(*m).to_string() == "e2e4")
            .unwrap();
        after_e4.play_unchecked(e4);
        let after_e4_xml = board_to_xml(after_e4.board(), true, "");
        let game_over_xml = board_to_xml(
            after_e4.board(),
            true,
            r#"<node package="com.chess" text="Kazandın!" bounds="[200,400][600,500]" />"#,
        );

        let dev = MockChessDevice {
            xml_seq: Mutex::new(vec![
                start_xml_black.clone(), // initial dump: standard starting board (White's turn!)
                start_xml_black,         // poll 1: still waiting for White
                after_e4_xml,            // poll 2: White played e4! Black now replies!
                game_over_xml,           // after Black's reply -> game over
            ]),
            ..Default::default()
        };
        let cb = RecordingCb::default();
        let skill = ChessSkill::with_timings(
            3,
            Duration::from_millis(120),
            1,
            1,
            5,
            0,
            Duration::from_secs(2),
        );
        let ctx = SkillContext {
            foreground: "com.chess/.MainActivity",
            cancel: &CancelHandle::new(),
            installed_apps: &[],
        };
        let out = skill.execute_with_context("satranç oyna", &ctx, &dev, &cb);
        assert_eq!(
            out,
            SkillOutcome::Handled("Maç bitti (1 hamle oynandı).".to_string())
        );
        assert_eq!(dev.taps.lock().unwrap().len(), 2);
        let statuses = cb.statuses.lock().unwrap();
        assert!(statuses
            .iter()
            .any(|(_, _, msg)| msg.contains("Beyazın ilk hamlesi bekleniyor")));
    }

    #[test]
    fn finds_mate_in_one_and_mate_in_two() {
        let scholars_fen = "r1bqkb1r/pppp1ppp/2n2n2/4p2Q/2B1P3/8/PPPP1PPP/RNB1K1NR w KQkq - 4 4";
        let pos1 = parse_fen_position(scholars_fen).unwrap();
        let bm1 = find_best_move(&pos1, 4, Duration::from_millis(200)).unwrap();
        assert_eq!(bm1.uci, "h5f7");
        assert!(bm1.san.contains('#'));
        assert!(bm1.is_mate);
        assert!(bm1.ends_game);

        let back_rank_fen = "6k1/5ppp/8/8/8/8/5PPP/R5K1 w - - 0 1";
        let pos2 = parse_fen_position(back_rank_fen).unwrap();
        let bm2 = find_best_move(&pos2, 4, Duration::from_millis(200)).unwrap();
        assert_eq!(bm2.uci, "a1a8");
        assert!(bm2.san.contains('#'));
        assert!(bm2.is_mate);
        assert!(bm2.ends_game);
    }

    #[test]
    fn maps_8x8_squares_for_white_and_black_perspectives() {
        let bounds = (0, 100, 800, 900);
        assert_eq!(square_to_screen_xy(bounds, Square::A8, false), (50, 150));
        assert_eq!(square_to_screen_xy(bounds, Square::H1, false), (750, 850));
        assert_eq!(square_to_screen_xy(bounds, Square::H1, true), (50, 150));
        assert_eq!(square_to_screen_xy(bounds, Square::A8, true), (750, 850));
    }

    #[test]
    fn triggers_strictly_avoid_menu_false_positives_and_classify_autoplay() {
        let skill = ChessSkill::new();
        for fg in ["com.android.launcher3", "com.chess/.MainActivity"] {
            for non_chess in ["normal oyna", "oyna butonuna bas", "satranç indir"] {
                assert!(!skill.can_handle(non_chess, fg));
            }
        }
        assert!(skill.can_handle("satranç oyna", "com.chess"));
        assert!(is_autoplay_command("satranç oyna"));
    }

    #[test]
    fn autoplay_reuses_poll_xml_without_redundant_dumps_and_stops_on_game_over() {
        let start_xml = r#"<hierarchy>
            <node package="com.chess" resource-id="com.chess:id/chess_board" bounds="[0,200][800,1000]">
                <node package="com.chess" content-desc="Black Rook a8" bounds="[0,200][100,300]" />
                <node package="com.chess" content-desc="Black Queen d8" bounds="[300,200][400,300]" />
                <node package="com.chess" content-desc="Black King e8" bounds="[400,200][500,300]" />
                <node package="com.chess" content-desc="Black Rook h8" bounds="[700,200][800,300]" />
                <node package="com.chess" content-desc="Black Pawn d7" bounds="[300,300][400,400]" />
                <node package="com.chess" content-desc="Black Pawn e7" bounds="[400,300][500,400]" />
                <node package="com.chess" content-desc="Black Pawn f7" bounds="[500,300][600,400]" />
                <node package="com.chess" content-desc="Black Pawn g7" bounds="[600,300][700,400]" />
                <node package="com.chess" content-desc="Black Pawn h7" bounds="[700,300][800,400]" />
                <node package="com.chess" content-desc="White Pawn d2" bounds="[300,800][400,900]" />
                <node package="com.chess" content-desc="White Pawn e2" bounds="[400,800][500,900]" />
                <node package="com.chess" content-desc="White Pawn f2" bounds="[500,800][600,900]" />
                <node package="com.chess" content-desc="White Pawn g2" bounds="[600,800][700,900]" />
                <node package="com.chess" content-desc="White Pawn h2" bounds="[700,800][800,900]" />
                <node package="com.chess" content-desc="White Rook a1" bounds="[0,900][100,1000]" />
                <node package="com.chess" content-desc="White Queen d1" bounds="[300,900][400,1000]" />
                <node package="com.chess" content-desc="White King e1" bounds="[400,900][500,1000]" />
                <node package="com.chess" content-desc="White Rook h1" bounds="[700,900][800,1000]" />
            </node>
        </hierarchy>"#;

        let p1 = parse_board_from_xml(start_xml);
        let pos1 = build_position_from_pieces(&p1.pieces, Color::White).unwrap();
        let bm1 = find_best_move(&pos1, 3, Duration::from_millis(180)).unwrap();
        let mut after_pos1 = pos1.clone();
        let m1 = pos1
            .legal_moves()
            .into_iter()
            .find(|m| UciMove::from_standard(*m).to_string() == bm1.uci)
            .unwrap();
        after_pos1.play_unchecked(m1);

        let after_white_1 = board_to_xml(after_pos1.board(), false, "");
        let mut opp_board = after_pos1.board().clone();
        let moved_pawn =
            if opp_board.piece_at(Square::H7).is_some() && opp_board.piece_at(Square::H6).is_none() {
                (Square::H7, Square::H6)
            } else {
                (Square::E7, Square::E6)
            };
        if let Some(pp) = opp_board.remove_piece_at(moved_pawn.0) {
            opp_board.set_piece_at(moved_pawn.1, pp);
        }
        let after_opp_1 = board_to_xml(&opp_board, false, "");
        let game_over_xml = board_to_xml(
            &opp_board,
            false,
            r#"<node package="com.chess" text="Kazandın!" bounds="[200,400][600,500]" />"#,
        );

        let dev = MockChessDevice {
            xml_seq: Mutex::new(vec![
                start_xml.to_string(),
                after_white_1,
                after_opp_1,
                game_over_xml,
            ]),
            ..Default::default()
        };
        let cb = RecordingCb::default();
        let skill = ChessSkill::with_timings(
            3,
            Duration::from_millis(180),
            1,
            1,
            5,
            0,
            Duration::from_secs(2),
        );
        let ctx = SkillContext {
            foreground: "com.chess/.MainActivity",
            cancel: &CancelHandle::new(),
            installed_apps: &[],
        };
        let out = skill.execute_with_context("satranç oyna", &ctx, &dev, &cb);
        let dumps = *dev.dump_count.lock().unwrap();
        assert_eq!(
            out,
            SkillOutcome::Handled("Maç bitti (2 hamle oynandı).".to_string())
        );
        assert_eq!(dumps, 4);
    }
}
