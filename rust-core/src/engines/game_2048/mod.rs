//! 0-token local 2048 game engine (Expectimax with snake-monotonicity heuristic).
//!
//! Handles both:
//! 1. Direct 16-cell board in command -> returns optimal swipe direction (0 tokens).
//! 2. On-screen 4x4 accessible XML 2048 grid -> computes best move and swipes via `executor.swipe`
//!    (supports single move or autonomous play loop with cancel & foreground checks).

use std::time::Duration;

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;

use crate::bridge::{CancelHandle, DeviceExecutor, StatusCallback};
use crate::skills::{
    normalize_command, sleep_cancellable_blocking, turkish_ascii_fold, Skill, SkillContext,
    SkillOutcome,
};

const OWN_PACKAGE_NAME: &str = "com.rustdive.app";

/// Snake-pattern positional weights encouraging the highest tile to stay in the top-left corner
/// with monotonic decreasing chains along rows.
const SNAKE_WEIGHTS: [f64; 16] = [
    65536.0, 32768.0, 16384.0, 8192.0,
    512.0,   1024.0,  2048.0,  4096.0,
    256.0,   128.0,   64.0,    32.0,
    2.0,     4.0,     8.0,     16.0,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir2048 {
    Up,
    Down,
    Left,
    Right,
}

impl Dir2048 {
    pub fn label_tr(self) -> &'static str {
        match self {
            Dir2048::Up => "Yukarı",
            Dir2048::Down => "Aşağı",
            Dir2048::Left => "Sola",
            Dir2048::Right => "Sağa",
        }
    }

    pub fn swipe_coords(self, bounds: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
        let (x1, y1, x2, y2) = bounds;
        let cx = (x1 + x2) / 2;
        let cy = (y1 + y2) / 2;
        let dx = ((x2 - x1) / 3).max(120);
        let dy = ((y2 - y1) / 3).max(120);
        match self {
            Dir2048::Left => (cx + dx / 2, cy, cx - dx / 2, cy),
            Dir2048::Right => (cx - dx / 2, cy, cx + dx / 2, cy),
            Dir2048::Up => (cx, cy + dy / 2, cx, cy - dy / 2),
            Dir2048::Down => (cx, cy - dy / 2, cx, cy + dy / 2),
        }
    }
}

fn slide_line(line: [u32; 4]) -> ([u32; 4], u32, bool) {
    let mut compact = [0u32; 4];
    let mut idx = 0usize;
    for &v in &line {
        if v != 0 {
            compact[idx] = v;
            idx += 1;
        }
    }

    let mut out = [0u32; 4];
    let mut out_idx = 0usize;
    let mut i = 0usize;
    let mut gained = 0u32;
    while i < 4 && compact[i] != 0 {
        if i + 1 < 4 && compact[i] == compact[i + 1] {
            let merged = compact[i] * 2;
            out[out_idx] = merged;
            gained += merged;
            out_idx += 1;
            i += 2;
        } else {
            out[out_idx] = compact[i];
            out_idx += 1;
            i += 1;
        }
    }

    let changed = out != line;
    (out, gained, changed)
}

/// Applies a 2048 move to `board`. Returns `Some((next_board, merge_score))` if legal (board changed).
pub fn apply_move_2048(board: &[u32; 16], dir: Dir2048) -> Option<([u32; 16], u32)> {
    let mut next = *board;
    let mut total_gain = 0u32;
    let mut any_changed = false;

    for i in 0..4 {
        let line = match dir {
            Dir2048::Left => [board[i * 4], board[i * 4 + 1], board[i * 4 + 2], board[i * 4 + 3]],
            Dir2048::Right => [board[i * 4 + 3], board[i * 4 + 2], board[i * 4 + 1], board[i * 4]],
            Dir2048::Up => [board[i], board[4 + i], board[8 + i], board[12 + i]],
            Dir2048::Down => [board[12 + i], board[8 + i], board[4 + i], board[i]],
        };
        let (slid, gain, changed) = slide_line(line);
        if changed {
            any_changed = true;
            total_gain += gain;
        }
        match dir {
            Dir2048::Left => {
                for c in 0..4 {
                    next[i * 4 + c] = slid[c];
                }
            }
            Dir2048::Right => {
                for c in 0..4 {
                    next[i * 4 + (3 - c)] = slid[c];
                }
            }
            Dir2048::Up => {
                for r in 0..4 {
                    next[r * 4 + i] = slid[r];
                }
            }
            Dir2048::Down => {
                for r in 0..4 {
                    next[(3 - r) * 4 + i] = slid[r];
                }
            }
        }
    }

    if any_changed {
        Some((next, total_gain))
    } else {
        None
    }
}

fn eval_board(board: &[u32; 16]) -> f64 {
    let mut score = 0.0f64;
    let mut empty = 0u32;
    let mut penalty = 0.0f64;

    for i in 0..16 {
        let v = board[i];
        if v == 0 {
            empty += 1;
        } else {
            score += (v as f64) * SNAKE_WEIGHTS[i];
        }
    }

    // Smoothness penalty between adjacent non-zero tiles.
    for r in 0..4 {
        for c in 0..4 {
            let v = board[r * 4 + c] as f64;
            if c + 1 < 4 {
                penalty += (v - board[r * 4 + c + 1] as f64).abs();
            }
            if r + 1 < 4 {
                penalty += (v - board[(r + 1) * 4 + c] as f64).abs();
            }
        }
    }

    score + (empty as f64) * 2048.0 - penalty * 0.5
}

fn expectimax(board: &[u32; 16], depth: u8, is_player: bool) -> f64 {
    if depth == 0 {
        return eval_board(board);
    }

    if is_player {
        let mut best = f64::NEG_INFINITY;
        for dir in [Dir2048::Up, Dir2048::Left, Dir2048::Right, Dir2048::Down] {
            if let Some((next, gain)) = apply_move_2048(board, dir) {
                let val = expectimax(&next, depth - 1, false) + (gain as f64) * 16.0;
                if val > best {
                    best = val;
                }
            }
        }
        if best.is_finite() {
            best
        } else {
            -1e9
        }
    } else {
        let mut empties = Vec::with_capacity(16);
        for (i, &v) in board.iter().enumerate() {
            if v == 0 {
                empties.push(i);
            }
        }
        if empties.is_empty() {
            return eval_board(board);
        }
        // Cap branching at 6 empty cells for sub-5ms response on mobile.
        let step = (empties.len() / 6).max(1);
        let mut total = 0.0f64;
        let mut count = 0.0f64;
        for &idx in empties.iter().step_by(step) {
            let mut b2 = *board;
            b2[idx] = 2;
            let mut b4 = *board;
            b4[idx] = 4;
            total += 0.9 * expectimax(&b2, depth - 1, true)
                + 0.1 * expectimax(&b4, depth - 1, true);
            count += 1.0;
        }
        total / count.max(1.0)
    }
}

/// Computes the optimal 2048 swipe direction using Expectimax with immediate-state tie-breaking
/// (prevents horizon-effect bouncing away from the top-left anchor corner on sparse boards).
pub fn best_move_2048(board: &[u32; 16]) -> Option<Dir2048> {
    let mut best_dir = None;
    let mut best_val = f64::NEG_INFINITY;

    for dir in [Dir2048::Up, Dir2048::Left, Dir2048::Right, Dir2048::Down] {
        if let Some((next, gain)) = apply_move_2048(board, dir) {
            let immediate = eval_board(&next);
            let future = expectimax(&next, 2, false);
            let val = immediate * 0.35 + future * 0.65 + (gain as f64) * 16.0;
            if val > best_val {
                best_val = val;
                best_dir = Some(dir);
            }
        }
    }
    best_dir
}

pub fn extract_board_2048_from_text(text: &str) -> Option<[u32; 16]> {
    let nums: Vec<u32> = text
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<u32>().ok())
        .filter(|&v| v == 0 || (v.is_power_of_two() && v >= 2 && v <= 131_072))
        .collect();
    if nums.len() == 16 {
        let mut board = [0u32; 16];
        board.copy_from_slice(&nums);
        return Some(board);
    }
    None
}

fn parse_rect_bounds(bounds: &str) -> Option<(i32, i32, i32, i32)> {
    let rest = bounds.trim().strip_prefix('[')?;
    let (first, second) = rest.split_once("][")?;
    let second = second.strip_suffix(']')?;
    let (x1s, y1s) = first.split_once(',')?;
    let (x2s, y2s) = second.split_once(',')?;
    let (x1, y1, x2, y2): (i32, i32, i32, i32) = (
        x1s.trim().parse().ok()?,
        y1s.trim().parse().ok()?,
        x2s.trim().parse().ok()?,
        y2s.trim().parse().ok()?,
    );
    if x2 > x1 && y2 > y1 {
        Some((x1, y1, x2, y2))
    } else {
        None
    }
}

#[derive(Debug, Clone)]
struct XmlTile {
    cx: i32,
    cy: i32,
    rect: (i32, i32, i32, i32),
    val: u32,
}

fn inspect_2048_node(e: &BytesStart<'_>, tiles: &mut Vec<XmlTile>) {
    let mut pkg = String::new();
    let mut text = String::new();
    let mut desc = String::new();
    let mut bounds: Option<(i32, i32, i32, i32)> = None;

    for attr in e.attributes().flatten() {
        let Ok(val) = attr.unescape_value() else {
            continue;
        };
        match attr.key.as_ref() {
            b"package" => pkg = val.into_owned(),
            b"text" => text = val.into_owned(),
            b"content-desc" => desc = val.into_owned(),
            b"bounds" => bounds = parse_rect_bounds(&val),
            _ => {}
        }
    }

    if pkg == OWN_PACKAGE_NAME {
        return;
    }
    let Some(rect @ (x1, y1, x2, y2)) = bounds else {
        return;
    };
    let w = x2 - x1;
    let h = y2 - y1;
    if !(60..=360).contains(&w) || !(60..=360).contains(&h) {
        return;
    }
    let ratio = w as f64 / h as f64;
    if !(0.75..=1.33).contains(&ratio) {
        return;
    }

    let label = if !text.trim().is_empty() {
        text.trim()
    } else {
        desc.trim()
    };

    let val = if label.is_empty() {
        0
    } else if let Ok(n) = label.parse::<u32>() {
        if n == 0 || (n.is_power_of_two() && n >= 2 && n <= 131_072) {
            n
        } else {
            return;
        }
    } else {
        return;
    };

    tiles.push(XmlTile {
        cx: (x1 + x2) / 2,
        cy: (y1 + y2) / 2,
        rect,
        val,
    });
}

pub fn parse_2048_from_xml(xml: &str) -> Option<([u32; 16], (i32, i32, i32, i32))> {
    let start = xml
        .find("<hierarchy")
        .or_else(|| xml.find("<?xml"))
        .or_else(|| xml.find('<'))?;
    let mut reader = Reader::from_str(&xml[start..]);
    reader.config_mut().trim_text(true);

    let mut tiles = Vec::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                if e.name().as_ref() == b"node" {
                    inspect_2048_node(e, &mut tiles);
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    if tiles.len() < 16 {
        return None;
    }

    let mut group: Vec<XmlTile> = Vec::new();
    for t in &tiles {
        let tw = t.rect.2 - t.rect.0;
        let th = t.rect.3 - t.rect.1;
        let cand: Vec<XmlTile> = tiles
            .iter()
            .filter(|o| {
                ((o.rect.2 - o.rect.0) - tw).abs() <= 12
                    && ((o.rect.3 - o.rect.1) - th).abs() <= 12
            })
            .cloned()
            .collect();
        if cand.len() == 16 {
            group = cand;
            break;
        }
    }
    if group.len() != 16 {
        return None;
    }

    let min_x = group.iter().map(|t| t.cx).min()?;
    let max_x = group.iter().map(|t| t.cx).max()?;
    let min_y = group.iter().map(|t| t.cy).min()?;
    let max_y = group.iter().map(|t| t.cy).max()?;
    let span_x = (max_x - min_x).max(1) as f64;
    let span_y = (max_y - min_y).max(1) as f64;

    let mut board = [0u32; 16];
    let mut seen = [false; 16];
    for tile in &group {
        let col = (((tile.cx - min_x) as f64 / span_x) * 3.0).round() as usize;
        let row = (((tile.cy - min_y) as f64 / span_y) * 3.0).round() as usize;
        if row >= 4 || col >= 4 {
            return None;
        }
        let idx = row * 4 + col;
        if seen[idx] {
            return None;
        }
        seen[idx] = true;
        board[idx] = tile.val;
    }

    let b_left = group.iter().map(|t| t.rect.0).min()?;
    let b_top = group.iter().map(|t| t.rect.1).min()?;
    let b_right = group.iter().map(|t| t.rect.2).max()?;
    let b_bottom = group.iter().map(|t| t.rect.3).max()?;
    Some((board, (b_left, b_top, b_right, b_bottom)))
}

pub struct Game2048Skill {
    swipe_ms: u32,
    settle_ms: u64,
    max_auto_moves: u32,
}

impl Game2048Skill {
    pub fn new() -> Self {
        Self {
            swipe_ms: 140,
            settle_ms: 180,
            max_auto_moves: 300,
        }
    }

    fn execute_inner(
        &self,
        command: &str,
        cancel: &CancelHandle,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        if let Some(board) = extract_board_2048_from_text(command) {
            return match best_move_2048(&board) {
                Some(dir) => SkillOutcome::Handled(format!(
                    "2048 en iyi hamle: {} [0 token]",
                    dir.label_tr()
                )),
                None => SkillOutcome::Handled("2048: oynanacak hamle kalmadı.".to_string()),
            };
        }

        let f = turkish_ascii_fold(&normalize_command(command));
        let autoplay = f.contains("oyna") || f.contains("otomatik") || f.contains("play");
        let max_moves = if autoplay { self.max_auto_moves } else { 1 };
        let mut played = 0u32;

        while played < max_moves {
            if cancel.is_cancelled() {
                return SkillOutcome::Handled(format!(
                    "2048 durduruldu ({played} hamle oynandı)."
                ));
            }
            let Ok(xml) = executor.dump_ui_xml() else {
                break;
            };
            let Some((board, bounds)) = parse_2048_from_xml(&xml) else {
                if played == 0 {
                    return SkillOutcome::PassToLlm(Some(
                        "2048 tahtası XML'de 4x4 hücre olarak okunamadı (Canvas olabilir). Mevcut oyunu kapatmadan take_screenshot ile devam et."
                            .to_string(),
                    ));
                }
                break;
            };
            let Some(dir) = best_move_2048(&board) else {
                return SkillOutcome::Handled(format!(
                    "2048 bitti ({played} hamle oynandı)."
                ));
            };
            callback.on_status(
                played + 1,
                "game_2048",
                &format!("2048 hamle {}: {}", played + 1, dir.label_tr()),
            );
            let (x1, y1, x2, y2) = dir.swipe_coords(bounds);
            if executor.swipe(x1, y1, x2, y2, self.swipe_ms).is_err() {
                break;
            }
            played += 1;
            if played < max_moves && sleep_cancellable_blocking(cancel, self.settle_ms) {
                return SkillOutcome::Handled(format!(
                    "2048 durduruldu ({played} hamle oynandı)."
                ));
            }
        }

        let _ = Duration::from_millis(0);
        SkillOutcome::Handled(format!("2048: {played} hamle oynandı [0 token]."))
    }
}

impl Default for Game2048Skill {
    fn default() -> Self {
        Self::new()
    }
}

impl Skill for Game2048Skill {
    fn name(&self) -> &'static str {
        "game_2048"
    }

    fn can_handle(&self, command: &str, foreground: &str) -> bool {
        let f = turkish_ascii_fold(&normalize_command(command));
        if f.contains("indir")
            || f.contains("yukle")
            || f.contains("play store")
            || f.contains("google play")
        {
            return false;
        }
        const TRIGGERS: &[&str] = &[
            "2048 oyna",
            "2048 hamle",
            "2048 coz",
            "2048 otomatik",
            "play 2048",
        ];
        if TRIGGERS.iter().any(|t| f.contains(t)) {
            return true;
        }
        let fg = foreground.to_ascii_lowercase();
        fg.contains("2048") && (f.contains("oyna") || f.contains("hamle") || f.contains("play"))
    }

    fn execute(
        &self,
        command: &str,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        self.execute_inner(command, &CancelHandle::new(), executor, callback)
    }

    fn execute_with_context(
        &self,
        command: &str,
        ctx: &SkillContext<'_>,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        self.execute_inner(command, ctx.cancel, executor, callback)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slides_and_merges_correctly() {
        let board = [
            2, 2, 4, 4,
            0, 0, 0, 0,
            0, 0, 0, 0,
            0, 0, 0, 0,
        ];
        let (next, gain) = apply_move_2048(&board, Dir2048::Left).unwrap();
        assert_eq!(&next[0..4], &[4, 8, 0, 0]);
        assert_eq!(gain, 12);
    }

    #[test]
    fn expectimax_prefers_top_left_merge() {
        let board = [
            128, 128, 0, 0,
            64,  0,   0, 0,
            0,   0,   0, 0,
            0,   0,   0, 0,
        ];
        let dir = best_move_2048(&board).unwrap();
        assert_eq!(dir, Dir2048::Left);
    }

    #[test]
    fn parses_4x4_xml_and_computes_swipe() {
        let mut xml = String::from("<hierarchy>");
        for r in 0..4 {
            for c in 0..4 {
                let x1 = 100 + c * 200;
                let y1 = 400 + r * 200;
                let txt = if r == 0 && c < 2 { "128" } else { "" };
                xml.push_str(&format!(
                    r#"<node package="com.game2048" text="{txt}" bounds="[{x1},{y1}][{},{}]" />"#,
                    x1 + 180,
                    y1 + 180
                ));
            }
        }
        xml.push_str("</hierarchy>");
        let (board, bounds) = parse_2048_from_xml(&xml).expect("parsed 4x4 xml");
        assert_eq!(board[0], 128);
        assert_eq!(board[1], 128);
        assert_eq!(bounds, (100, 400, 880, 1180));
        assert_eq!(best_move_2048(&board), Some(Dir2048::Left));
    }
}
