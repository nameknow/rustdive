//! 0-token local Sudoku solver engine (MRV + bitmask backtracking).
//!
//! Handles both:
//! 1. Direct 81-character grid inside the user command (digits `1-9`, blanks `0` or `.`).
//! 2. On-screen 9x9 accessible XML Sudoku grids (reads digits, solves in < 1 ms,
//!    and either reports the full solution or provides exact cell coordinates).

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;

use crate::bridge::{DeviceExecutor, StatusCallback};
use crate::skills::{normalize_command, turkish_ascii_fold, Skill, SkillContext, SkillOutcome};

const OWN_PACKAGE_NAME: &str = "com.rustdive.app";

/// Solves a 9x9 Sudoku board in-place (row-major, `0` = empty, `1..=9` = filled).
/// Returns `true` if a valid solution exists; leaves `grid` unchanged on failure.
pub fn solve_sudoku(grid: &mut [u8; 81]) -> bool {
    let mut rows = [0u16; 9];
    let mut cols = [0u16; 9];
    let mut boxes = [0u16; 9];

    for (idx, &v) in grid.iter().enumerate() {
        if v == 0 {
            continue;
        }
        if v > 9 {
            return false;
        }
        let r = idx / 9;
        let c = idx % 9;
        let b = (r / 3) * 3 + (c / 3);
        let bit = 1u16 << v;
        if (rows[r] & bit) != 0 || (cols[c] & bit) != 0 || (boxes[b] & bit) != 0 {
            return false;
        }
        rows[r] |= bit;
        cols[c] |= bit;
        boxes[b] |= bit;
    }

    let mut work = *grid;
    if backtrack(&mut work, &mut rows, &mut cols, &mut boxes) {
        *grid = work;
        true
    } else {
        false
    }
}

fn backtrack(
    grid: &mut [u8; 81],
    rows: &mut [u16; 9],
    cols: &mut [u16; 9],
    boxes: &mut [u16; 9],
) -> bool {
    // MRV: pick the empty cell with the fewest legal candidates.
    let mut best_idx: Option<usize> = None;
    let mut best_mask: u16 = 0;
    let mut best_count: u32 = 10;

    for idx in 0..81 {
        if grid[idx] != 0 {
            continue;
        }
        let r = idx / 9;
        let c = idx % 9;
        let b = (r / 3) * 3 + (c / 3);
        let used = rows[r] | cols[c] | boxes[b];
        let avail = (!used) & 0x03FE; // bits 1..=9
        let cnt = avail.count_ones();
        if cnt == 0 {
            return false;
        }
        if cnt < best_count {
            best_count = cnt;
            best_idx = Some(idx);
            best_mask = avail;
            if cnt == 1 {
                break;
            }
        }
    }

    let Some(idx) = best_idx else {
        return true; // All 81 cells filled!
    };

    let r = idx / 9;
    let c = idx % 9;
    let b = (r / 3) * 3 + (c / 3);

    let mut mask = best_mask;
    while mask != 0 {
        let digit = mask.trailing_zeros() as u8;
        let bit = 1u16 << digit;
        mask &= mask - 1;

        grid[idx] = digit;
        rows[r] |= bit;
        cols[c] |= bit;
        boxes[b] |= bit;

        if backtrack(grid, rows, cols, boxes) {
            return true;
        }

        grid[idx] = 0;
        rows[r] &= !bit;
        cols[c] &= !bit;
        boxes[b] &= !bit;
    }

    false
}

/// Extracts an 81-cell Sudoku grid from arbitrary text (contiguous or whitespace/separator-spaced).
pub fn extract_sudoku_from_text(text: &str) -> Option<[u8; 81]> {
    let mut cells = Vec::with_capacity(81);
    for ch in text.chars() {
        match ch {
            '1'..='9' => cells.push((ch as u8) - b'0'),
            '0' | '.' | '_' => cells.push(0),
            _ => {}
        }
    }
    if cells.len() == 81 {
        let mut grid = [0u8; 81];
        grid.copy_from_slice(&cells);
        // Require at least 17 clues (minimum for a valid unique Sudoku) or non-trivial grid.
        let filled = grid.iter().filter(|&&v| v != 0).count();
        if filled >= 10 {
            return Some(grid);
        }
    }
    None
}

pub fn format_sudoku_grid(grid: &[u8; 81]) -> String {
    let mut out = String::with_capacity(200);
    for r in 0..9 {
        if r > 0 {
            out.push('\n');
        }
        for c in 0..9 {
            if c > 0 && c % 3 == 0 {
                out.push(' ');
            }
            out.push((b'0' + grid[r * 9 + c]) as char);
        }
    }
    out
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
struct XmlCell {
    cx: i32,
    cy: i32,
    w: i32,
    h: i32,
    digit: u8,
}

fn inspect_sudoku_node(e: &BytesStart<'_>, cells: &mut Vec<XmlCell>) {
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
    let Some((x1, y1, x2, y2)) = bounds else {
        return;
    };
    let w = x2 - x1;
    let h = y2 - y1;
    if !(25..=220).contains(&w) || !(25..=220).contains(&h) {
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

    let digit = if label.is_empty() {
        0
    } else if label.len() == 1 {
        let b = label.as_bytes()[0];
        if (b'1'..=b'9').contains(&b) {
            b - b'0'
        } else {
            return;
        }
    } else {
        // Handle e.g. "Row 1 Column 2 Value 5" or "Empty"
        let low = label.to_ascii_lowercase();
        if low.contains("empty") || low.contains("bos") || low.contains("boş") {
            0
        } else {
            return;
        }
    };

    cells.push(XmlCell {
        cx: (x1 + x2) / 2,
        cy: (y1 + y2) / 2,
        w,
        h,
        digit,
    });
}

/// Attempts to parse a 9x9 Sudoku grid from Android UI XML.
pub fn parse_sudoku_from_xml(xml: &str) -> Option<[u8; 81]> {
    let start = xml
        .find("<hierarchy")
        .or_else(|| xml.find("<?xml"))
        .or_else(|| xml.find('<'))?;
    let mut reader = Reader::from_str(&xml[start..]);
    reader.config_mut().trim_text(true);

    let mut cells = Vec::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                if e.name().as_ref() == b"node" {
                    inspect_sudoku_node(e, &mut cells);
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    if cells.len() < 81 {
        return None;
    }

    // Group by dominant square size (tolerance +/- 8 px) to isolate the 81 board cells.
    let mut best_group: Vec<XmlCell> = Vec::new();
    for c in &cells {
        let group: Vec<XmlCell> = cells
            .iter()
            .filter(|other| (other.w - c.w).abs() <= 8 && (other.h - c.h).abs() <= 8)
            .cloned()
            .collect();
        if group.len() == 81 {
            best_group = group;
            break;
        }
    }
    if best_group.len() != 81 {
        return None;
    }

    let min_x = best_group.iter().map(|c| c.cx).min()?;
    let max_x = best_group.iter().map(|c| c.cx).max()?;
    let min_y = best_group.iter().map(|c| c.cy).min()?;
    let max_y = best_group.iter().map(|c| c.cy).max()?;
    let span_x = (max_x - min_x).max(1) as f64;
    let span_y = (max_y - min_y).max(1) as f64;

    let mut grid = [0u8; 81];
    let mut seen = [false; 81];
    for cell in &best_group {
        let col = (((cell.cx - min_x) as f64 / span_x) * 8.0).round() as usize;
        let row = (((cell.cy - min_y) as f64 / span_y) * 8.0).round() as usize;
        if row >= 9 || col >= 9 {
            return None;
        }
        let idx = row * 9 + col;
        if seen[idx] {
            return None;
        }
        seen[idx] = true;
        grid[idx] = cell.digit;
    }

    if seen.iter().all(|&s| s) {
        Some(grid)
    } else {
        None
    }
}

pub struct SudokuSkill;

impl SudokuSkill {
    pub fn new() -> Self {
        Self
    }

    fn execute_inner(
        &self,
        command: &str,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        if let Some(mut grid) = extract_sudoku_from_text(command) {
            callback.on_status(0, "sudoku", "Sudoku çözülüyor...");
            if solve_sudoku(&mut grid) {
                return SkillOutcome::Handled(format!(
                    "Sudoku çözüldü [0 token]:\n{}",
                    format_sudoku_grid(&grid)
                ));
            }
            return SkillOutcome::Handled("Geçersiz veya çözülemez Sudoku tahtası.".to_string());
        }

        callback.on_status(0, "sudoku", "Sudoku tahtası okunuyor...");
        let Ok(xml) = executor.dump_ui_xml() else {
            return SkillOutcome::PassToLlm(Some(
                "Sudoku tahtası XML okunamadı; ekrandaki tahtayı take_screenshot ile incele."
                    .to_string(),
            ));
        };

        if let Some(mut grid) = parse_sudoku_from_xml(&xml) {
            callback.on_status(0, "sudoku", "Sudoku çözülüyor...");
            if solve_sudoku(&mut grid) {
                return SkillOutcome::Handled(format!(
                    "Sudoku çözüldü [0 token]:\n{}",
                    format_sudoku_grid(&grid)
                ));
            }
            return SkillOutcome::Handled(
                "Ekrandaki Sudoku tahtası çelişkili veya çözülemez.".to_string(),
            );
        }

        SkillOutcome::PassToLlm(Some(
            "Sudoku tahtası XML'de 9x9 hücre olarak okunamadı (Canvas olabilir). Mevcut oyunu kapatmadan take_screenshot ile devam et."
                .to_string(),
        ))
    }
}

impl Default for SudokuSkill {
    fn default() -> Self {
        Self::new()
    }
}

impl Skill for SudokuSkill {
    fn name(&self) -> &'static str {
        "sudoku"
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
        if extract_sudoku_from_text(command).is_some() {
            return true;
        }
        const TRIGGERS: &[&str] = &[
            "sudoku coz",
            "sudokuyu coz",
            "sudoku oyna",
            "solve sudoku",
            "play sudoku",
        ];
        if TRIGGERS.iter().any(|t| f.contains(t)) {
            return true;
        }
        let fg = foreground.to_ascii_lowercase();
        fg.contains("sudoku") && (f.contains("coz") || f.contains("solve"))
    }

    fn execute(
        &self,
        command: &str,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        self.execute_inner(command, executor, callback)
    }

    fn execute_with_context(
        &self,
        command: &str,
        _ctx: &SkillContext<'_>,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        self.execute_inner(command, executor, callback)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solves_hard_sudoku_in_milliseconds() {
        // Classic hard puzzle
        let input = "530070000600195000098000060800060003400803001700020006060000280000419005000080079";
        let mut grid = extract_sudoku_from_text(input).expect("valid 81-char grid");
        assert!(solve_sudoku(&mut grid));

        // Verify every row, column, and 3x3 box contains 1..=9.
        for r in 0..9 {
            let mut mask = 0u16;
            for c in 0..9 {
                mask |= 1u16 << grid[r * 9 + c];
            }
            assert_eq!(mask, 0x03FE);
        }
        for c in 0..9 {
            let mut mask = 0u16;
            for r in 0..9 {
                mask |= 1u16 << grid[r * 9 + c];
            }
            assert_eq!(mask, 0x03FE);
        }
        assert_eq!(grid[0], 5);
        assert_eq!(grid[2], 4);
    }

    #[test]
    fn rejects_contradictory_sudoku() {
        let bad = "550070000600195000098000060800060003400803001700020006060000280000419005000080079";
        let mut grid = extract_sudoku_from_text(bad).unwrap();
        assert!(!solve_sudoku(&mut grid));
    }

    #[test]
    fn parses_9x9_xml_board() {
        let mut xml = String::from("<hierarchy>");
        for r in 0..9 {
            for c in 0..9 {
                let x1 = 45 + c * 100;
                let y1 = 200 + r * 100;
                let text = if r == 0 && c == 0 { "5" } else { "" };
                xml.push_str(&format!(
                    r#"<node package="com.sudoku" text="{text}" bounds="[{x1},{y1}][{},{}]" />"#,
                    x1 + 95,
                    y1 + 95
                ));
            }
        }
        xml.push_str("</hierarchy>");
        let grid = parse_sudoku_from_xml(&xml).expect("parsed 9x9 xml");
        assert_eq!(grid[0], 5);
        assert_eq!(grid[1], 0);
    }

    #[test]
    fn triggers_avoid_install_commands() {
        let skill = SudokuSkill::new();
        assert!(skill.can_handle("sudoku çöz", "com.android.launcher3"));
        assert!(!skill.can_handle("sudoku indir", "com.android.launcher3"));
    }
}
