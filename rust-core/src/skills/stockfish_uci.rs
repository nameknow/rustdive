//! Zero-dependency UCI client for Stockfish 19 (`sf_19`) ARM64 Android binary.
//!
//! Designed for Android 10–15 W^X compliance: launched from
//! `applicationInfo.nativeLibraryDir + "/libstockfish.so"` with
//! `android:extractNativeLibs="true"` and `useLegacyPackaging = true`.
//! Falls back seamlessly to the existing pure-Rust search engine if unavailable.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UciScore {
    Cp(i32),
    Mate(i32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UciBestMove {
    pub uci: String,
    pub ponder: Option<String>,
    pub score: Option<UciScore>,
    pub depth: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct StockfishConfig {
    pub threads: u32,
    pub hash_mb: u32,
    pub move_overhead_ms: u32,
    pub default_movetime_ms: u64,
    pub init_timeout: Duration,
    pub extra_search_grace: Duration,
}

impl Default for StockfishConfig {
    fn default() -> Self {
        Self {
            threads: 2,
            hash_mb: 32,
            move_overhead_ms: 30,
            default_movetime_ms: 250,
            init_timeout: Duration::from_secs(5),
            extra_search_grace: Duration::from_millis(1_500),
        }
    }
}

pub struct StockfishUci {
    child: Child,
    stdin: ChildStdin,
    stdout_rx: Receiver<std::io::Result<String>>,
    config: StockfishConfig,
    alive: bool,
}

impl StockfishUci {
    /// Spawns Stockfish (or a mock UCI script), completes handshake, and applies options.
    pub fn spawn<P: AsRef<Path>>(path: P, config: StockfishConfig) -> Result<Self, String> {
        let mut child = Command::new(path.as_ref())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("failed to spawn stockfish at {:?}: {}", path.as_ref(), e))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "stockfish stdin pipe unavailable".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "stockfish stdout pipe unavailable".to_string())?;

        let (tx, stdout_rx) = mpsc::channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) => break,
                    Ok(_) => {
                        let trimmed = line.trim_end_matches(&['\r', '\n'][..]).to_string();
                        if tx.send(Ok(trimmed)).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e));
                        break;
                    }
                }
            }
        });

        let mut engine = Self {
            child,
            stdin,
            stdout_rx,
            config: config.clone(),
            alive: true,
        };

        engine.send_line("uci")?;
        engine.wait_for_prefix("uciok", config.init_timeout)?;

        // Stockfish recommends setting Hash after Threads.
        engine.send_line(&format!("setoption name Threads value {}", config.threads))?;
        engine.send_line(&format!("setoption name Hash value {}", config.hash_mb))?;
        engine.send_line(&format!(
            "setoption name Move Overhead value {}",
            config.move_overhead_ms
        ))?;
        engine.send_line("isready")?;
        engine.wait_for_prefix("readyok", config.init_timeout)?;

        Ok(engine)
    }

    pub fn is_alive(&self) -> bool {
        self.alive
    }

    pub fn new_game(&mut self) -> Result<(), String> {
        self.send_line("ucinewgame")?;
        self.send_line("isready")?;
        self.wait_for_prefix("readyok", self.config.init_timeout)
    }

    /// Validates FEN against control characters / malformed fields before sending to Stockfish 19.
    pub fn validate_fen(fen: &str) -> Result<String, String> {
        let trimmed = fen.trim();
        if trimmed.is_empty() || trimmed.contains('\n') || trimmed.contains('\r') || trimmed.contains('\0') {
            return Err("invalid FEN: empty or contains control characters".to_string());
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() != 6 {
            return Err(format!("invalid FEN: expected 6 fields, got {}", parts.len()));
        }
        if parts[0].split('/').count() != 8 {
            return Err("invalid FEN: board must have 8 ranks".to_string());
        }
        if parts[1] != "w" && parts[1] != "b" {
            return Err("invalid FEN: side to move must be 'w' or 'b'".to_string());
        }
        Ok(trimmed.to_string())
    }

    pub fn best_move_fen(&mut self, fen: &str, movetime_ms: Option<u64>) -> Result<UciBestMove, String> {
        let clean_fen = Self::validate_fen(fen)?;
        let mt = movetime_ms.unwrap_or(self.config.default_movetime_ms);
        self.send_line(&format!("position fen {}", clean_fen))?;
        self.send_line(&format!("go movetime {}", mt))?;

        let deadline = Instant::now() + Duration::from_millis(mt) + self.config.extra_search_grace;
        let mut last_score: Option<UciScore> = None;
        let mut last_depth: Option<u32> = None;

        loop {
            let line = match self.recv_line_before(deadline) {
                Ok(l) => l,
                Err(e) => {
                    if self.alive {
                        let _ = self.send_line("stop");
                    }
                    return Err(e);
                }
            };

            if let Some(err) = line.strip_prefix("info string CRITICAL ERROR") {
                self.alive = false;
                return Err(format!("stockfish critical error:{}", err));
            }

            if line.starts_with("info ") {
                if let Some((depth, score)) = parse_info_line(&line) {
                    if depth.is_some() {
                        last_depth = depth;
                    }
                    if score.is_some() {
                        last_score = score;
                    }
                }
                continue;
            }

            if line.starts_with("bestmove ") {
                let mut parts = line.split_whitespace();
                let _ = parts.next();
                let uci = parts
                    .next()
                    .ok_or_else(|| format!("malformed bestmove line: {}", line))?;
                if uci == "(none)" {
                    return Err("stockfish returned bestmove (none)".to_string());
                }
                let ponder = match (parts.next(), parts.next()) {
                    (Some("ponder"), Some(p)) if p != "(none)" => Some(p.to_string()),
                    _ => None,
                };
                return Ok(UciBestMove {
                    uci: uci.to_string(),
                    ponder,
                    score: last_score,
                    depth: last_depth,
                });
            }
        }
    }

    fn send_line(&mut self, cmd: &str) -> Result<(), String> {
        if !self.alive {
            return Err("stockfish process is not alive".to_string());
        }
        writeln!(self.stdin, "{}", cmd)
            .and_then(|_| self.stdin.flush())
            .map_err(|e| {
                self.alive = false;
                format!("failed to write '{}' to stockfish: {}", cmd, e)
            })
    }

    fn wait_for_prefix(&mut self, expected: &str, timeout: Duration) -> Result<(), String> {
        let deadline = Instant::now() + timeout;
        loop {
            let line = self.recv_line_before(deadline)?;
            if let Some(err) = line.strip_prefix("info string CRITICAL ERROR") {
                self.alive = false;
                return Err(format!("stockfish critical error:{}", err));
            }
            if line == expected || line.starts_with(expected) {
                return Ok(());
            }
        }
    }

    fn recv_line_before(&mut self, deadline: Instant) -> Result<String, String> {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(|| "stockfish response timed out".to_string())?;
        match self.stdout_rx.recv_timeout(remaining) {
            Ok(Ok(line)) => Ok(line),
            Ok(Err(e)) => {
                self.alive = false;
                Err(format!("stockfish stdout read error: {}", e))
            }
            Err(RecvTimeoutError::Timeout) => Err("stockfish response timed out".to_string()),
            Err(RecvTimeoutError::Disconnected) => {
                self.alive = false;
                Err("stockfish process exited unexpectedly".to_string())
            }
        }
    }
}

impl Drop for StockfishUci {
    fn drop(&mut self) {
        if self.alive {
            let _ = writeln!(self.stdin, "quit");
            let _ = self.stdin.flush();
        }
        let deadline = Instant::now() + Duration::from_millis(150);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn parse_info_line(line: &str) -> Option<(Option<u32>, Option<UciScore>)> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    let mut depth = None;
    let mut score = None;
    let mut i = 0;
    while i < tokens.len() {
        match tokens[i] {
            "depth" => {
                if let Some(val) = tokens.get(i + 1).and_then(|s| s.parse::<u32>().ok()) {
                    depth = Some(val);
                    i += 1;
                }
            }
            "score" => match (tokens.get(i + 1), tokens.get(i + 2)) {
                (Some(&"cp"), Some(v)) => {
                    if let Ok(cp) = v.parse::<i32>() {
                        score = Some(UciScore::Cp(cp));
                        i += 2;
                    }
                }
                (Some(&"mate"), Some(v)) => {
                    if let Ok(m) = v.parse::<i32>() {
                        score = Some(UciScore::Mate(m));
                        i += 2;
                    }
                }
                _ => {}
            },
            _ => {}
        }
        i += 1;
    }
    if depth.is_some() || score.is_some() {
        Some((depth, score))
    } else {
        None
    }
}

/// Serializes an 8x8 board into a Stockfish-19-compliant 6-field FEN.
pub fn to_fen(
    board: &[[Option<char>; 8]; 8],
    white_to_move: bool,
    castling: u8,
    ep_square: Option<(u8, u8)>,
    halfmove_clock: u16,
    fullmove_number: u32,
) -> String {
    let mut placement = String::with_capacity(64);
    for (r_idx, rank) in board.iter().enumerate() {
        if r_idx > 0 {
            placement.push('/');
        }
        let mut empty = 0u8;
        for sq in rank {
            match sq {
                Some(ch) => {
                    if empty > 0 {
                        placement.push((b'0' + empty) as char);
                        empty = 0;
                    }
                    placement.push(*ch);
                }
                None => empty += 1,
            }
        }
        if empty > 0 {
            placement.push((b'0' + empty) as char);
        }
    }
    let stm = if white_to_move { "w" } else { "b" };
    let mut castle = String::new();
    if castling & 0b0001 != 0 { castle.push('K'); }
    if castling & 0b0010 != 0 { castle.push('Q'); }
    if castling & 0b0100 != 0 { castle.push('k'); }
    if castling & 0b1000 != 0 { castle.push('q'); }
    if castle.is_empty() { castle.push('-'); }
    let ep = match ep_square {
        Some((file, rank)) if file < 8 && (rank == 3 || rank == 6) => {
            format!("{}{}", (b'a' + file) as char, rank)
        }
        _ => "-".to_string(),
    };
    format!(
        "{} {} {} {} {} {}",
        placement,
        stm,
        castle,
        ep,
        halfmove_clock.min(32_767),
        fullmove_number.clamp(1, 100_000)
    )
}


use crate::bridge::{CancelHandle, DeviceExecutor, StatusCallback};
use crate::skills::{
    normalize_tr, sleep_cancellable_blocking, Skill, SkillContext, SkillOutcome,
};

fn parse_square_coords(sq: &str) -> Option<(u8, u8)> {
    let b = sq.as_bytes();
    if b.len() != 2 {
        return None;
    }
    let file = b[0].to_ascii_lowercase().checked_sub(b'a')?;
    let rank = b[1].checked_sub(b'1')?;
    if file < 8 && rank < 8 {
        Some((file, rank))
    } else {
        None
    }
}

fn square_xy(bounds: (i32, i32, i32, i32), file: u8, rank: u8, black_at_bottom: bool) -> (i32, i32) {
    let (left, top, right, bottom) = bounds;
    let (col, row) = if black_at_bottom {
        (7 - file as i32, rank as i32)
    } else {
        (file as i32, 7 - rank as i32)
    };
    let x = left + ((2 * col + 1) * (right - left)) / 16;
    let y = top + ((2 * row + 1) * (bottom - top)) / 16;
    (x, y)
}

fn parse_uci_endpoints(uci: &str) -> Option<((u8, u8), (u8, u8), bool)> {
    let trimmed = uci.trim();
    if trimmed.len() < 4 || trimmed.len() > 5 {
        return None;
    }
    let from = parse_square_coords(&trimmed[0..2])?;
    let to = parse_square_coords(&trimmed[2..4])?;
    let promo = trimmed.len() == 5;
    Some((from, to, promo))
}

fn format_uci_score(score: &Option<UciScore>) -> String {
    match score {
        Some(UciScore::Mate(m)) => {
            if *m >= 0 { format!("M{m}") } else { format!("-M{}", m.abs()) }
        }
        Some(UciScore::Cp(cp)) => {
            let p = *cp as f32 / 100.0;
            if p >= 0.0 { format!("+{p:.2}") } else { format!("{p:.2}") }
        }
        None => "0.00".to_string(),
    }
}

fn extract_fen_candidate(command: &str) -> Option<String> {
    let tokens: Vec<&str> = command
        .split_whitespace()
        .map(|t| t.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | '(' | ')' | '`')))
        .collect();
    for i in 0..tokens.len() {
        let ranks: Vec<&str> = tokens[i].split('/').collect();
        if ranks.len() != 8 {
            continue;
        }
        let valid_board = ranks.iter().all(|r| {
            let mut cnt = 0u32;
            for ch in r.chars() {
                match ch {
                    '1'..='8' => cnt += ch as u32 - '0' as u32,
                    'p' | 'n' | 'b' | 'r' | 'q' | 'k' | 'P' | 'N' | 'B' | 'R' | 'Q' | 'K' => cnt += 1,
                    _ => return false,
                }
            }
            cnt == 8
        });
        if !valid_board {
            continue;
        }
        let turn = tokens.get(i + 1).copied().filter(|t| matches!(*t, "w" | "b")).unwrap_or("w");
        let base = if tokens.get(i + 1).copied().map_or(false, |t| matches!(t, "w" | "b")) { i + 2 } else { i + 1 };
        let castle = tokens.get(base).copied().filter(|t| *t == "-" || t.bytes().all(|b| matches!(b, b'K' | b'Q' | b'k' | b'q'))).unwrap_or("-");
        let ep = tokens.get(base + 1).copied().filter(|t| *t == "-" || parse_square_coords(t).is_some()).unwrap_or("-");
        let half = tokens.get(base + 2).copied().filter(|t| t.parse::<u32>().is_ok()).unwrap_or("0");
        let full = tokens.get(base + 3).copied().filter(|t| t.parse::<u32>().map(|n| n >= 1).unwrap_or(false)).unwrap_or("1");
        return Some(format!("{} {turn} {castle} {ep} {half} {full}", tokens[i]));
    }
    None
}

/// Stockfish 19 UCI skill wrapper. Runs before pure-Rust `ChessSkill` ONLY when a valid
/// `libstockfish.so` path is configured and present on disk; falls back seamlessly to
/// `ChessSkill` on any spawn/UCI error or when the board is rendered on Canvas.
pub struct StockfishChessSkill {
    binary_path: String,
    movetime_ms: u64,
}

impl StockfishChessSkill {
    pub fn new(binary_path: String) -> Self {
        Self {
            binary_path,
            movetime_ms: 250,
        }
    }

    pub fn is_available(&self) -> bool {
        !self.binary_path.trim().is_empty() && Path::new(&self.binary_path).exists()
    }

    pub fn compute_fen_move(&self, fen: &str) -> Result<UciBestMove, String> {
        let mut engine = StockfishUci::spawn(&self.binary_path, StockfishConfig::default())?;
        engine.best_move_fen(fen, Some(self.movetime_ms))
    }

    /// Executes a single UCI move tap sequence on screen given board `bounds`.
    pub fn tap_uci_move(
        bounds: (i32, i32, i32, i32),
        uci: &str,
        black_at_bottom: bool,
        cancel: &CancelHandle,
        executor: &dyn DeviceExecutor,
    ) -> Result<bool, String> {
        let ((ff, fr), (tf, tr), is_promo) =
            parse_uci_endpoints(uci).ok_or_else(|| format!("geçersiz UCI hamlesi: {uci}"))?;
        let (fx, fy) = square_xy(bounds, ff, fr, black_at_bottom);
        let (tx, ty) = square_xy(bounds, tf, tr, black_at_bottom);
        executor.tap(fx, fy)?;
        if sleep_cancellable_blocking(cancel, 60) {
            return Ok(false);
        }
        executor.tap(tx, ty)?;
        if is_promo {
            if sleep_cancellable_blocking(cancel, 60) {
                return Ok(false);
            }
            executor.tap(tx, ty)?;
        }
        Ok(true)
    }
}

impl Skill for StockfishChessSkill {
    fn name(&self) -> &'static str {
        "stockfish_chess"
    }

    fn can_handle(&self, command: &str, _foreground: &str) -> bool {
        if !self.is_available() {
            return false;
        }
        let norm = normalize_tr(command);
        if norm.contains("indir") || norm.contains("yukle") || norm.contains("play store") {
            return false;
        }
        extract_fen_candidate(command).is_some()
    }

    fn execute(
        &self,
        command: &str,
        _executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        let Some(fen) = extract_fen_candidate(command) else {
            return SkillOutcome::PassToLlm(None);
        };
        callback.on_status(0, "chess", "Stockfish 19 hesaplıyor...");
        match self.compute_fen_move(&fen) {
            Ok(bm) => SkillOutcome::Handled(format!(
                "Stockfish 19 en iyi hamle: {} [derinlik {}, skor {}]",
                bm.uci,
                bm.depth.unwrap_or(0),
                format_uci_score(&bm.score)
            )),
            Err(_) => SkillOutcome::PassToLlm(None),
        }
    }

    fn execute_with_context(
        &self,
        command: &str,
        _ctx: &SkillContext<'_>,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        self.execute(command, executor, callback)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    fn write_mock_script(name: &str, body: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("{}_{}", name, std::process::id()));
        std::fs::write(&path, body).unwrap();
        #[cfg(unix)]
        {
            let mut perms = std::fs::metadata(&path).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&path, perms).unwrap();
        }
        path
    }

    #[test]
    fn test_parse_info_line_cp_and_mate() {
        let line = "info depth 14 seldepth 20 multipv 1 score cp 48 nodes 90000 pv e2e4";
        assert_eq!(parse_info_line(line), Some((Some(14), Some(UciScore::Cp(48)))));
        let mate = "info depth 7 score mate -2 pv g7g8";
        assert_eq!(parse_info_line(mate), Some((Some(7), Some(UciScore::Mate(-2)))));
    }

    #[test]
    fn test_validate_fen_blocks_injection() {
        assert!(StockfishUci::validate_fen("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1").is_ok());
        assert!(StockfishUci::validate_fen("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1\nquit").is_err());
        assert!(StockfishUci::validate_fen("bad_fen").is_err());
    }

    #[test]
    #[cfg(unix)]
    fn test_mock_uci_handshake_and_bestmove() {
        let script = write_mock_script(
            "mock_sf_ok",
            "#!/bin/sh\nwhile IFS= read -r line; do\n  case \"$line\" in\n    uci) echo \"id name MockSF 19\"; echo \"uciok\" ;;\n    isready) echo \"readyok\" ;;\n    go*)\n      echo \"info depth 12 score cp 35 pv e2e4 e7e5\"\n      echo \"bestmove e2e4 ponder e7e5\"\n      ;;\n    quit) exit 0 ;;\n  esac\ndone\n",
        );
        let mut engine = StockfishUci::spawn(&script, StockfishConfig::default()).unwrap();
        let res = engine
            .best_move_fen("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1", Some(250))
            .unwrap();
        assert_eq!(res.uci, "e2e4");
        assert_eq!(res.ponder.as_deref(), Some("e7e5"));
        assert_eq!(res.score, Some(UciScore::Cp(35)));
        assert_eq!(res.depth, Some(12));
        drop(engine);
        let _ = std::fs::remove_file(script);
    }

    #[test]
    #[cfg(unix)]
    fn test_mock_uci_critical_error_marks_dead() {
        let script = write_mock_script(
            "mock_sf_err",
            "#!/bin/sh\nwhile IFS= read -r line; do\n  case \"$line\" in\n    uci) echo \"uciok\" ;;\n    isready) echo \"readyok\" ;;\n    position*)\n      echo \"info string CRITICAL ERROR: invalid position\"\n      exit 1\n      ;;\n  esac\ndone\n",
        );
        let mut engine = StockfishUci::spawn(&script, StockfishConfig::default()).unwrap();
        let err = engine
            .best_move_fen("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1", Some(100))
            .unwrap_err();
        assert!(err.contains("critical error"));
        assert!(!engine.is_alive());
        let _ = std::fs::remove_file(script);
    }

    #[test]
    fn test_missing_binary_triggers_fallback() {
        assert!(StockfishUci::spawn("/nonexistent/libstockfish.so", StockfishConfig::default()).is_err());
    }
}
