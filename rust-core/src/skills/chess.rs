use std::time::{Duration, Instant};

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use shakmaty::fen::Fen;
use shakmaty::san::SanPlus;
use shakmaty::uci::UciMove;
use shakmaty::{
    Board, CastlingMode, Chess, Color, File, FromSetup, Move, Piece, Position, Rank, Role, Setup,
    Square,
};

use crate::bridge::{CancelHandle, DeviceExecutor, StatusCallback};
use crate::skills::{
    normalize_command, sleep_cancellable_blocking, turkish_ascii_fold, Skill, SkillContext,
    SkillOutcome,
};

pub const DEFAULT_SEARCH_DEPTH: u8 = 4;
pub const DEFAULT_SEARCH_BUDGET_MS: u64 = 180;
const MAX_QUIESCENCE_DEPTH: u8 = 4;
const INF_SCORE: i32 = 32_000;
const MATE_SCORE: i32 = 30_000;
const OWN_PACKAGE_NAME: &str = "com.rustdive.app";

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

const PST_KING: [i32; 64] = [
    20, 30, 10, 0, 0, 10, 30, 20,
    20, 20, 0, 0, 0, 0, 20, 20,
    -10, -20, -20, -20, -20, -20, -20, -10,
    -20, -30, -30, -40, -40, -30, -30, -20,
    -30, -40, -40, -50, -50, -40, -40, -30,
    -30, -40, -40, -50, -50, -40, -40, -30,
    -30, -40, -40, -50, -50, -40, -40, -30,
    -30, -40, -40, -50, -50, -40, -40, -30,
];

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
}

fn role_value(role: Role) -> i32 {
    match role {
        Role::Pawn => 100,
        Role::Knight => 320,
        Role::Bishop => 330,
        Role::Rook => 500,
        Role::Queen => 900,
        Role::King => 20_000,
    }
}

fn pst_value(role: Role, color: Color, sq: Square) -> i32 {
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
        Role::King => PST_KING[idx],
    }
}

fn evaluate(pos: &Chess) -> i32 {
    let mut white_score = 0i32;
    let mut black_score = 0i32;
    for (sq, piece) in pos.board().iter() {
        let val = role_value(piece.role) + pst_value(piece.role, piece.color, sq);
        match piece.color {
            Color::White => white_score += val,
            Color::Black => black_score += val,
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

fn move_order_score(m: Move, pv_move: Option<Move>) -> i32 {
    if pv_move == Some(m) {
        return 100_000;
    }
    let mut score = 0i32;
    if let Some(promo) = m.promotion() {
        score += 20_000 + role_value(promo);
    }
    if let Some(victim) = m.capture() {
        score += 10_000 + role_value(victim) * 10 - role_value(m.role());
    }
    if m.is_castle() {
        score += 500;
    }
    let to = m.to();
    let f = to.file() as i32;
    let r = to.rank() as i32;
    if (2..=5).contains(&f) && (2..=5).contains(&r) {
        score += 30;
    }
    score
}

struct SearchState {
    deadline: Instant,
    nodes: u64,
    aborted: bool,
    allow_abort: bool,
}

impl SearchState {
    fn check_abort(&mut self) -> bool {
        if !self.allow_abort {
            return false;
        }
        self.nodes += 1;
        if self.nodes & 1023 == 0 && Instant::now() >= self.deadline {
            self.aborted = true;
        }
        self.aborted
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
    if stand_pat > alpha {
        alpha = stand_pat;
    }

    let mut captures = pos.capture_moves();
    captures.sort_by_cached_key(|&m| -move_order_score(m, None));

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
    depth: u8,
    ply: i32,
    mut alpha: i32,
    beta: i32,
    state: &mut SearchState,
) -> i32 {
    if state.check_abort() {
        return 0;
    }
    let moves = pos.legal_moves();
    if moves.is_empty() {
        return if pos.is_check() {
            -MATE_SCORE + ply
        } else {
            0
        };
    }
    if depth == 0 {
        return quiescence(pos, alpha, beta, MAX_QUIESCENCE_DEPTH, state);
    }

    let mut ordered = moves;
    ordered.sort_by_cached_key(|&m| -move_order_score(m, None));

    let mut best = -INF_SCORE;
    for m in ordered {
        let mut next = pos.clone();
        next.play_unchecked(m);
        let score = -negamax(&next, depth - 1, ply + 1, -beta, -alpha, state);
        if state.aborted {
            return 0;
        }
        if score > best {
            best = score;
        }
        if score > alpha {
            alpha = score;
        }
        if alpha >= beta {
            break;
        }
    }
    best
}

/// Computes the best legal move for `pos` using iterative-deepening alpha-beta + quiescence search.
pub fn find_best_move(pos: &Chess, max_depth: u8, budget: Duration) -> Result<BestMove, String> {
    let legal = pos.legal_moves();
    if legal.is_empty() {
        return if pos.is_check() {
            Err("Mat durumu: oynanacak yasal hamle yok.".to_string())
        } else {
            Err("Pat / oyun sonu: oynanacak yasal hamle yok.".to_string())
        };
    }

    let target_depth = max_depth.clamp(1, 5);
    let start = Instant::now();
    let deadline = start + budget;
    let mut best_move = legal[0];
    let mut best_score = 0i32;
    let mut completed_depth = 0u8;

    for depth in 1..=target_depth {
        let mut state = SearchState {
            deadline,
            nodes: 0,
            aborted: false,
            // Guarantee depth 1 always completes so we always return a searched legal move.
            allow_abort: depth > 1,
        };

        let mut ordered = pos.legal_moves();
        ordered.sort_by_cached_key(|&m| -move_order_score(m, Some(best_move)));

        let mut alpha = -INF_SCORE;
        let beta = INF_SCORE;
        let mut iter_best_move = ordered[0];
        let mut iter_best_score = -INF_SCORE;

        for m in ordered {
            let mut next = pos.clone();
            next.play_unchecked(m);
            let score = -negamax(&next, depth - 1, 1, -beta, -alpha, &mut state);
            if state.aborted {
                break;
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

fn board_signature(pieces: &[(Square, Piece, i32)]) -> Vec<(Square, Piece)> {
    let mut sig: Vec<(Square, Piece)> = pieces.iter().map(|&(sq, piece, _)| (sq, piece)).collect();
    sig.sort_by_key(|(sq, _)| *sq as u8);
    sig
}

fn board_signature_from_pos(pos: &Chess) -> Vec<(Square, Piece)> {
    let mut sig: Vec<(Square, Piece)> = pos.board().iter().collect();
    sig.sort_by_key(|(sq, _)| *sq as u8);
    sig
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
    pieces: Vec<(Square, Piece, i32)>, // (sq, piece, center_y)
}

fn parse_piece_node_label(label: &str) -> Option<(Square, Piece)> {
    let f = turkish_ascii_fold(label);
    let tokens: Vec<&str> = f
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.len() < 2 {
        return None;
    }

    // Compact notation e.g. "wP e2" or "bK e8"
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

    let mut color = None;
    let mut role = None;
    let mut square = None;

    for tok in tokens {
        if color.is_none() {
            color = match tok {
                "white" | "beyaz" => Some(Color::White),
                "black" | "siyah" => Some(Color::Black),
                _ => None,
            };
            if color.is_some() {
                continue;
            }
        }
        if role.is_none() {
            role = match tok {
                "pawn" | "piyon" => Some(Role::Pawn),
                "knight" | "at" => Some(Role::Knight),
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

fn inspect_xml_node(e: &BytesStart<'_>, best_named: &mut Option<((i32, i32, i32, i32), i64)>, best_square: &mut Option<((i32, i32, i32, i32), i64)>, pieces: &mut Vec<(Square, Piece, i32)>) {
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

    let candidate_label = if !desc.trim().is_empty() {
        desc.trim()
    } else {
        text.trim()
    };
    if !candidate_label.is_empty() {
        if let Some((sq, piece)) = parse_piece_node_label(candidate_label) {
            let cy = (y1 + y2) / 2;
            if !pieces.iter().any(|(existing_sq, _, _)| *existing_sq == sq) {
                pieces.push((sq, piece, cy));
            }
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

fn detect_black_at_bottom(pieces: &[(Square, Piece, i32)]) -> bool {
    let mut white_y_sum = 0i64;
    let mut white_n = 0i64;
    let mut black_y_sum = 0i64;
    let mut black_n = 0i64;
    for (_, piece, cy) in pieces {
        match piece.color {
            Color::White => {
                white_y_sum += *cy as i64;
                white_n += 1;
            }
            Color::Black => {
                black_y_sum += *cy as i64;
                black_n += 1;
            }
        }
    }
    if white_n > 0 && black_n > 0 {
        let white_avg = white_y_sum as f64 / white_n as f64;
        let black_avg = black_y_sum as f64 / black_n as f64;
        // Larger Y is closer to the bottom of the screen.
        return black_avg > white_avg;
    }
    false
}

fn build_position_from_pieces(pieces: &[(Square, Piece, i32)], turn: Color) -> Result<Chess, String> {
    if pieces.len() < 2 {
        return Err("Yetersiz taş bilgisi.".to_string());
    }
    let mut board = Board::empty();
    for &(sq, piece, _) in pieces {
        board.set_piece_at(sq, piece);
    }
    let mut setup = Setup::empty();
    setup.board = board;
    setup.turn = turn;
    Chess::from_setup(setup, CastlingMode::Standard)
        .map_err(|e| format!("XML tahta pozisyonu geçersiz: {e}"))
}

/// Computes the best move for the `compute_chess_move` agent tool and optionally returns
/// exact tap pixel coordinates when board `bounds` (`"[x1,y1][x2,y2]"`) are supplied.
pub fn compute_move_for_tool(
    fen: &str,
    bounds: Option<&str>,
    black_at_bottom: bool,
) -> Result<String, String> {
    let pos = parse_fen_position(fen)?;
    let bm = find_best_move(
        &pos,
        DEFAULT_SEARCH_DEPTH,
        Duration::from_millis(DEFAULT_SEARCH_BUDGET_MS),
    )?;
    let score_str = format_score(&bm);

    if let Some(b_str) = bounds.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(rect) = parse_rect_bounds(b_str) {
            let (fx, fy) = square_to_screen_xy(rect, bm.from, black_at_bottom);
            let (tx, ty) = square_to_screen_xy(rect, bm.to, black_at_bottom);
            return Ok(format!(
                "En iyi hamle: {} ({}) | skor {} | derinlik {} | tap_from=({fx},{fy}) -> tap_to=({tx},{ty})",
                bm.san, bm.uci, score_str, bm.depth
            ));
        }
    }

    Ok(format!(
        "En iyi hamle: {} ({}) | skor {} | derinlik {}",
        bm.san, bm.uci, score_str, bm.depth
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
        Self {
            search_depth: DEFAULT_SEARCH_DEPTH,
            search_budget: Duration::from_millis(DEFAULT_SEARCH_BUDGET_MS),
            tap_delay_ms: 150,
            post_move_settle_ms: 500,
            opponent_poll_ms: 700,
            opponent_settle_ms: 300,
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

    fn execute_autoplay(
        &self,
        command: &str,
        initial_xml: &str,
        initial_parsed: ParsedXmlBoard,
        cancel: &CancelHandle,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        let locked_bounds = match initial_parsed.bounds {
            Some(b) => b,
            None => {
                return SkillOutcome::PassToLlm(Some(
                    "Satranç tahtası sınırları bulunamadı.".to_string(),
                ));
            }
        };
        let black_at_bottom = detect_black_at_bottom(&initial_parsed.pieces);
        let my_color = command_turn_hint(command).unwrap_or(if black_at_bottom {
            Color::Black
        } else {
            Color::White
        });

        let mut moves_played: u32 = 0;
        let mut parse_retries: u32 = 0;
        let mut pending_xml: Option<(String, ParsedXmlBoard)> =
            Some((initial_xml.to_string(), initial_parsed));

        while moves_played < self.max_autoplay_moves {
            if cancel.is_cancelled() {
                return SkillOutcome::Handled(format!(
                    "Otonom satranç durduruldu ({moves_played} hamle oynandı)."
                ));
            }
            if !Self::is_still_chess_foreground(executor) {
                return SkillOutcome::Handled(format!(
                    "Satranç uygulamasından çıkıldı ({moves_played} hamle oynandı)."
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
                        if sleep_cancellable_blocking(cancel, self.opponent_settle_ms) {
                            return SkillOutcome::Handled(format!(
                                "Otonom satranç durduruldu ({moves_played} hamle oynandı)."
                            ));
                        }
                        continue;
                    }
                }
            };

            if detect_game_over_marker(&xml).is_some() {
                return SkillOutcome::Handled(format!(
                    "Maç bitti ({moves_played} hamle oynandı)."
                ));
            }

            let pos = match build_position_from_pieces(&parsed.pieces, my_color) {
                Ok(p) => {
                    parse_retries = 0;
                    p
                }
                Err(_) => {
                    parse_retries += 1;
                    if parse_retries >= 3 {
                        return SkillOutcome::Handled(format!(
                            "Tahta pozisyonu okunamadı, maç sonlandırıldı ({moves_played} hamle oynandı)."
                        ));
                    }
                    if sleep_cancellable_blocking(cancel, self.opponent_settle_ms) {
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

            let bm = match find_best_move(&pos, self.search_depth, self.search_budget) {
                Ok(m) => m,
                Err(_) => {
                    return SkillOutcome::Handled(format!(
                        "Maç bitti ({moves_played} hamle oynandı)."
                    ));
                }
            };

            let pre_sig = board_signature(&parsed.pieces);
            let expected_after_sig = pos
                .legal_moves()
                .into_iter()
                .find(|m| UciMove::from_standard(*m).to_string() == bm.uci)
                .map(|m| {
                    let mut next = pos.clone();
                    next.play_unchecked(m);
                    board_signature_from_pos(&next)
                })
                .unwrap_or_default();

            callback.on_status(
                moves_played + 1,
                "chess",
                &format!("Hamle {}: {} ({})", moves_played + 1, bm.san, format_score(&bm)),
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

            let after_xml = match executor.dump_ui_xml() {
                Ok(x) => x,
                Err(_) => String::new(),
            };
            if !after_xml.is_empty() && detect_game_over_marker(&after_xml).is_some() {
                return SkillOutcome::Handled(format!(
                    "Maç bitti ({moves_played} hamle oynandı)."
                ));
            }

            let after_parsed = parse_board_from_xml(&after_xml);
            let after_sig = board_signature(&after_parsed.pieces);
            if !after_sig.is_empty()
                && !expected_after_sig.is_empty()
                && after_sig != expected_after_sig
                && after_sig != pre_sig
            {
                if sleep_cancellable_blocking(cancel, self.opponent_settle_ms) {
                    return SkillOutcome::Handled(format!(
                        "Otonom satranç durduruldu ({moves_played} hamle oynandı)."
                    ));
                }
                continue;
            }

            let wait_start = Instant::now();
            let mut opponent_moved = false;
            while wait_start.elapsed() < self.opponent_timeout {
                if cancel.is_cancelled() {
                    return SkillOutcome::Handled(format!(
                        "Otonom satranç durduruldu ({moves_played} hamle oynandı)."
                    ));
                }
                callback.on_status(moves_played, "chess", "Rakip hamlesi bekleniyor...");
                if sleep_cancellable_blocking(cancel, self.opponent_poll_ms) {
                    return SkillOutcome::Handled(format!(
                        "Otonom satranç durduruldu ({moves_played} hamle oynandı)."
                    ));
                }
                if !Self::is_still_chess_foreground(executor) {
                    return SkillOutcome::Handled(format!(
                        "Satranç uygulamasından çıkıldı ({moves_played} hamle oynandı)."
                    ));
                }
                let Ok(poll_xml) = executor.dump_ui_xml() else {
                    continue;
                };
                if detect_game_over_marker(&poll_xml).is_some() {
                    return SkillOutcome::Handled(format!(
                        "Maç bitti ({moves_played} hamle oynandı)."
                    ));
                }
                let poll_parsed = parse_board_from_xml(&poll_xml);
                let poll_sig = board_signature(&poll_parsed.pieces);
                if !poll_sig.is_empty() && poll_sig != after_sig {
                    if sleep_cancellable_blocking(cancel, self.opponent_settle_ms) {
                        return SkillOutcome::Handled(format!(
                            "Otonom satranç durduruldu ({moves_played} hamle oynandı)."
                        ));
                    }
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
        // Path 1: Direct FEN inside user command -> 0-token calculation without touching screen.
        if let Some(fen) = extract_fen_from_text(command) {
            callback.on_status(0, "skill", "Satranç hamlesi hesaplanıyor...");
            let pos = match parse_fen_position(&fen) {
                Ok(p) => p,
                Err(e) => return SkillOutcome::Handled(format!("FEN hatası: {e}")),
            };
            return match find_best_move(&pos, self.search_depth, self.search_budget) {
                Ok(bm) => SkillOutcome::Handled(format!(
                    "En iyi hamle: {} ({}) [derinlik {}, skor {}]",
                    bm.san,
                    bm.uci,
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
                    "Satranç tahtası XML okunamadı ({e}). take_screenshot ile FEN okuyup compute_chess_move aracını çağır; asla hamle uydurma."
                )));
            }
        };

        let parsed = parse_board_from_xml(&xml);
        if is_autoplay_command(command) && !parsed.pieces.is_empty() && parsed.bounds.is_some() {
            return self.execute_autoplay(command, &xml, parsed, cancel, executor, callback);
        }
        if is_autoplay_command(command)
            && parsed.pieces.is_empty()
            && !is_chess_foreground(foreground)
            && parsed.bounds.is_none()
        {
            return SkillOutcome::PassToLlm(Some(
                "Aktif satranç tahtası bulunamadı; satranç uygulamasını açıp tahta ekranına geç."
                    .to_string(),
            ));
        }

        if !parsed.pieces.is_empty() {
            let black_at_bottom = detect_black_at_bottom(&parsed.pieces);
            let turn = command_turn_hint(command).unwrap_or(if black_at_bottom {
                Color::Black
            } else {
                Color::White
            });

            if let Ok(pos) = build_position_from_pieces(&parsed.pieces, turn) {
                callback.on_status(0, "skill", "En iyi hamle hesaplanıyor...");
                match find_best_move(&pos, self.search_depth, self.search_budget) {
                    Ok(bm) => {
                        let score_str = format_score(&bm);
                        if let Some(bounds) = parsed.bounds {
                            if !is_suggest_only(command) {
                                callback.on_status(
                                    0,
                                    "skill",
                                    &format!("Hamle oynanıyor: {}", bm.san),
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
                                            "Hamle oynandı: {} ({}) [skor {}]",
                                            bm.san, bm.uci, score_str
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
                            "En iyi hamle: {} ({}) [derinlik {}, skor {}]",
                            bm.san, bm.uci, bm.depth, score_str
                        ));
                    }
                    Err(e) => return SkillOutcome::Handled(e),
                }
            }
        }

        // Path 3: Canvas-rendered board -> ask LLM ONLY to read FEN via vision and call compute_chess_move.
        let bounds_note = match parsed.bounds {
            Some((x1, y1, x2, y2)) => format!("bounds=\"[{x1},{y1}][{x2},{y2}]\""),
            None => "bounds bilinmiyor (ekran görüntüsünden tahmin et)".to_string(),
        };
        SkillOutcome::PassToLlm(Some(format!(
            "Satranç tahtası Canvas üzerinde çizili (XML'de taş yok), {bounds_note}. take_screenshot ile tahtanın FEN'ini oku, ardından MUTLAKA compute_chess_move(fen, {bounds_note}, black) aracını çağır; asla hamle uydurma ve dönen koordinatlara tap_xy ile tıkla."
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
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct MockChessDevice {
        xml: Mutex<String>,
        xml_seq: Mutex<Vec<String>>,
        foreground: Mutex<String>,
        taps: Mutex<Vec<(i32, i32)>>,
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

        let pos = parse_fen_position(fen).unwrap();
        let bm = find_best_move(&pos, 3, Duration::from_millis(180)).unwrap();
        assert!(pos
            .legal_moves()
            .iter()
            .any(|m| UciMove::from_standard(*m).to_string() == bm.uci));
    }

    #[test]
    fn finds_mate_in_one_scholars_and_back_rank() {
        // Scholar's mate: Qxf7#
        let scholars_fen = "r1bqkb1r/pppp1ppp/2n2n2/4p2Q/2B1P3/8/PPPP1PPP/RNB1K1NR w KQkq - 4 4";
        let pos1 = parse_fen_position(scholars_fen).unwrap();
        let bm1 = find_best_move(&pos1, 3, Duration::from_millis(180)).unwrap();
        assert_eq!(bm1.uci, "h5f7");
        assert!(bm1.san.contains('#'));
        assert!(bm1.is_mate);
        assert!(bm1.ends_game);

        // Back-rank mate: Ra8#
        let back_rank_fen = "6k1/5ppp/8/8/8/8/5PPP/R5K1 w - - 0 1";
        let pos2 = parse_fen_position(back_rank_fen).unwrap();
        let bm2 = find_best_move(&pos2, 3, Duration::from_millis(180)).unwrap();
        assert_eq!(bm2.uci, "a1a8");
        assert!(bm2.san.contains('#'));
        assert!(bm2.is_mate);
        assert!(bm2.ends_game);
    }

    #[test]
    fn rejects_invalid_fen_and_protects_castling_coordinates() {
        assert!(parse_fen_position("not a valid fen").is_err());
        assert!(parse_fen_position("8/8/8/8/8/8/8/8 w - - 0 1").is_err());

        let white_castle = Move::Castle {
            king: Square::E1,
            rook: Square::H1,
        };
        assert_eq!(
            move_tap_squares(white_castle, Color::White),
            Some((Square::E1, Square::G1))
        );
        let black_queenside = Move::Castle {
            king: Square::E8,
            rook: Square::A8,
        };
        assert_eq!(
            move_tap_squares(black_queenside, Color::Black),
            Some((Square::E8, Square::C8))
        );
    }

    #[test]
    fn maps_8x8_squares_for_white_and_black_perspectives() {
        let bounds = (0, 100, 800, 900); // 100x100 squares
        assert_eq!(square_to_screen_xy(bounds, Square::A8, false), (50, 150));
        assert_eq!(square_to_screen_xy(bounds, Square::H8, false), (750, 150));
        assert_eq!(square_to_screen_xy(bounds, Square::A1, false), (50, 850));
        assert_eq!(square_to_screen_xy(bounds, Square::H1, false), (750, 850));
        assert_eq!(square_to_screen_xy(bounds, Square::E2, false), (450, 750));
        assert_eq!(square_to_screen_xy(bounds, Square::E4, false), (450, 550));

        // Black at bottom flips both axes.
        assert_eq!(square_to_screen_xy(bounds, Square::H1, true), (50, 150));
        assert_eq!(square_to_screen_xy(bounds, Square::A8, true), (750, 850));
        assert_eq!(square_to_screen_xy(bounds, Square::E2, true), (350, 250));
    }

    #[test]
    fn triggers_strictly_avoid_menu_false_positives_and_classify_autoplay() {
        let skill = ChessSkill::new();
        for fg in ["com.android.launcher3", "com.chess/.MainActivity", "org.lichess.mobileapp/.Main"] {
            for non_chess in [
                "normal oyna",
                "hızlı oyna",
                "botla oyna",
                "yeni oyun",
                "oyna butonuna bas",
                "oyna",
                "move",
                "satranç indir",
            ] {
                assert!(
                    !skill.can_handle(non_chess, fg),
                    "false trigger for '{non_chess}' on fg '{fg}'"
                );
                assert!(
                    !is_autoplay_command(non_chess),
                    "false autoplay for '{non_chess}'"
                );
            }
        }

        for auto in [
            "satranç oyna",
            "satrancı oyna",
            "maçı oyna",
            "benim yerime oyna",
            "otomatik oyna",
            "oyunu oyna",
            "play chess",
            "auto play chess",
        ] {
            assert!(skill.can_handle(auto, "com.chess"), "missed '{auto}'");
            assert!(is_autoplay_command(auto), "expected autoplay for '{auto}'");
        }

        for single in [
            "satranç hamlesi",
            "en iyi hamle",
            "hamle yap",
            "hamle öner",
            "sıradaki hamle",
            "best move",
            "chess move",
        ] {
            assert!(skill.can_handle(single, "com.android.launcher3"), "missed '{single}'");
            assert!(!is_autoplay_command(single), "unexpected autoplay for '{single}'");
        }
    }

    #[test]
    fn detect_game_over_marker_matches_phrases_and_avoids_substrings() {
        assert_eq!(
            detect_game_over_marker(r#"<hierarchy><node package="com.chess" text="Kazandın!" /></hierarchy>"#),
            Some("kazandin")
        );
        assert_eq!(
            detect_game_over_marker(r#"<hierarchy><node package="com.chess" text="Game Review" /></hierarchy>"#),
            Some("game review")
        );
        assert_eq!(
            detect_game_over_marker(r#"<hierarchy><node package="com.chess" content-desc="Draw" /></hierarchy>"#),
            Some("draw")
        );
        assert_eq!(
            detect_game_over_marker(r#"<hierarchy><node package="com.chess" text="Pat" /></hierarchy>"#),
            Some("pat")
        );
        // Must not false-trigger on substrings or own overlay nodes
        assert_eq!(
            detect_game_over_marker(r#"<hierarchy><node package="com.chess" text="Kapat" /><node package="com.chess" text="Drawer" /></hierarchy>"#),
            None
        );
        assert_eq!(
            detect_game_over_marker(r#"<hierarchy><node package="com.rustdive.app" text="Kazandın!" /></hierarchy>"#),
            None
        );
    }

    #[test]
    fn reads_xml_pieces_and_taps_move_or_hands_off_canvas_board() {
        // Accessible XML board with White mate-in-1 (Ra8#)
        let xml_pieces = r#"<hierarchy>
            <node package="com.chess" resource-id="com.chess:id/chess_board" bounds="[0,200][800,1000]">
                <node package="com.chess" content-desc="Black King g8" bounds="[600,200][700,300]" />
                <node package="com.chess" content-desc="Black Pawn f7" bounds="[500,300][600,400]" />
                <node package="com.chess" content-desc="Black Pawn g7" bounds="[600,300][700,400]" />
                <node package="com.chess" content-desc="Black Pawn h7" bounds="[700,300][800,400]" />
                <node package="com.chess" content-desc="White Rook a1" bounds="[0,900][100,1000]" />
                <node package="com.chess" content-desc="White King g1" bounds="[600,900][700,1000]" />
            </node>
        </hierarchy>"#;
        let dev = MockChessDevice {
            xml: Mutex::new(xml_pieces.to_string()),
            ..Default::default()
        };
        let skill = ChessSkill::new();
        let out = skill.execute("hamle yap beyaz", &dev, &NoopCb);
        match out {
            SkillOutcome::Handled(s) => assert!(s.contains("Ra8#"), "got: {s}"),
            other => panic!("expected Handled mate tap, got {other:?}"),
        }
        // a1 center = (50, 950), a8 center = (50, 250)
        assert_eq!(*dev.taps.lock().unwrap(), vec![(50, 950), (50, 250)]);

        // Canvas board without piece nodes -> PassToLlm with bounds + compute_chess_move hint
        let xml_canvas = r#"<hierarchy>
            <node package="com.chess" resource-id="com.chess:id/board_view" bounds="[40,300][1040,1300]" />
        </hierarchy>"#;
        let dev_canvas = MockChessDevice {
            xml: Mutex::new(xml_canvas.to_string()),
            ..Default::default()
        };
        match skill.execute("en iyi hamle", &dev_canvas, &NoopCb) {
            SkillOutcome::PassToLlm(Some(hint)) => {
                assert!(hint.contains("[40,300][1040,1300]"), "got: {hint}");
                assert!(hint.contains("compute_chess_move"), "got: {hint}");
            }
            other => panic!("expected PassToLlm with hint, got {other:?}"),
        }
    }

    #[test]
    fn autoplay_plays_two_moves_waits_for_opponent_and_stops_on_game_over() {
        // Position 1: Balanced opening-like setup where move 1 is NOT mate-in-1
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
        // Build exact post-move board signature dynamically by running find_best_move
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

        let board_to_xml = |b: &Board, extra_node: &str| -> String {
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
                let (x, y) = square_to_screen_xy((0, 200, 800, 1000), sq, false);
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
        };

        let after_white_1 = board_to_xml(after_pos1.board(), "");
        // Opponent replies with a non-capturing black pawn move (h7 -> h6 or e7 -> e6)
        let mut opp_board = after_pos1.board().clone();
        let moved_pawn = if opp_board.piece_at(Square::H7).is_some() && opp_board.piece_at(Square::H6).is_none() {
            (Square::H7, Square::H6)
        } else {
            (Square::E7, Square::E6)
        };
        if let Some(pp) = opp_board.remove_piece_at(moved_pawn.0) {
            opp_board.set_piece_at(moved_pawn.1, pp);
        }
        let after_opp_1 = board_to_xml(&opp_board, "");
        let parsed_aw = parse_board_from_xml(&after_white_1);
        let parsed_ao = parse_board_from_xml(&after_opp_1);
        assert!(!parsed_aw.pieces.is_empty(), "after_white_1 failed to parse: {after_white_1}");
        assert!(!parsed_ao.pieces.is_empty(), "after_opp_1 failed to parse: {after_opp_1}");
        assert_ne!(board_signature(&parsed_aw.pieces), board_signature(&parsed_ao.pieces));
        let game_over_xml = board_to_xml(
            &opp_board,
            r#"<node package="com.chess" text="Kazandın!" bounds="[200,400][600,500]" />"#,
        );

        let dev = MockChessDevice {
            xml_seq: Mutex::new(vec![
                start_xml.to_string(),
                after_white_1.clone(), // settle read (still waiting)
                after_white_1,         // poll 1 (unchanged -> emits waiting status)
                after_opp_1.clone(),   // poll 2 (opponent moved!)
                after_opp_1,           // turn 2 board read
                game_over_xml,         // settle read after move 2 -> game over!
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
            1,
            Duration::from_secs(2),
        );
        let ctx = SkillContext {
            foreground: "com.chess/.MainActivity",
            cancel: &CancelHandle::new(),
            installed_apps: &[],
        };
        let out = skill.execute_with_context("satranç oyna", &ctx, &dev, &cb);
        let taps = dev.taps.lock().unwrap().clone();
        let statuses = cb.statuses.lock().unwrap().clone();
        let remaining = dev.xml_seq.lock().unwrap().len();
        assert_eq!(
            out,
            SkillOutcome::Handled("Maç bitti (2 hamle oynandı).".to_string()),
            "bm1={bm1:?} taps={taps:?} statuses={statuses:?} remaining={remaining}"
        );
        assert_eq!(taps.len(), 4);
        assert!(statuses
            .iter()
            .any(|(_, phase, msg)| phase == "chess" && msg == "Rakip hamlesi bekleniyor..."));
    }

    #[test]
    fn autoplay_cancels_immediately_and_exits_when_leaving_chess_app() {
        let board_xml = r#"<hierarchy>
            <node package="com.chess" resource-id="com.chess:id/chess_board" bounds="[0,200][800,1000]">
                <node package="com.chess" content-desc="Black King e8" bounds="[400,200][500,300]" />
                <node package="com.chess" content-desc="Black Pawn e7" bounds="[400,300][500,400]" />
                <node package="com.chess" content-desc="White Rook a1" bounds="[0,900][100,1000]" />
                <node package="com.chess" content-desc="White King g1" bounds="[600,900][700,1000]" />
            </node>
        </hierarchy>"#;

        // 1) Cancel during opponent wait
        let cancel = CancelHandle::new();
        let cancel_trigger = cancel.clone();
        let dev = Arc::new(MockChessDevice {
            xml: Mutex::new(board_xml.to_string()),
            ..Default::default()
        });
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            cancel_trigger.cancel();
        });
        let start = Instant::now();
        let skill = ChessSkill::with_timings(
            2,
            Duration::from_millis(80),
            1,
            1,
            50,
            1,
            Duration::from_secs(5),
        );
        let ctx = SkillContext {
            foreground: "com.chess/.MainActivity",
            cancel: &cancel,
            installed_apps: &[],
        };
        let out = skill.execute_with_context("benim yerime oyna", &ctx, dev.as_ref(), &NoopCb);
        handle.join().unwrap();
        assert!(start.elapsed() < Duration::from_secs(1));
        match out {
            SkillOutcome::Handled(s) => assert!(s.contains("durduruldu"), "got: {s}"),
            other => panic!("expected cancelled Handled, got {other:?}"),
        }

        // 2) Exits cleanly when foreground leaves com.chess / org.lichess
        let dev_away = MockChessDevice {
            xml: Mutex::new(board_xml.to_string()),
            foreground: Mutex::new("com.android.launcher3/.Launcher".to_string()),
            ..Default::default()
        };
        let ctx_away = SkillContext {
            foreground: "com.android.launcher3/.Launcher",
            cancel: &CancelHandle::new(),
            installed_apps: &[],
        };
        match skill.execute_with_context("otomatik oyna", &ctx_away, &dev_away, &NoopCb) {
            SkillOutcome::Handled(s) => assert!(s.contains("çıkıldı") && s.contains("0 hamle"), "got: {s}"),
            other => panic!("expected foreground-exit Handled, got {other:?}"),
        }
    }
}
