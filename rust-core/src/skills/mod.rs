pub mod app_control;
pub mod chess;
pub mod direct_tap;
pub mod play_store;
pub mod routines;
pub mod stockfish_uci;
pub mod system_control;
pub mod universal_intent;
pub mod workflow_cache;

use std::time::{Duration, Instant};

use crate::bridge::{CancelHandle, DeviceExecutor, StatusCallback};
use crate::xml_pruner::{prune_xml, PrunedUiTree};

pub const UI_STABLE_POLL_INTERVAL_MS: u64 = 300;
pub const UI_STABLE_MAX_WAIT_MS: u64 = 3600;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillOutcome {
    /// Command was completely solved locally with 0 LLM tokens.
    Handled(String),
    /// Could not be fully handled locally; pass to LLM with an optional short hint.
    PassToLlm(Option<String>),
}

pub struct SkillContext<'a> {
    pub foreground: &'a str,
    pub cancel: &'a CancelHandle,
    pub installed_apps: &'a [(String, String)],
}

/// Extensible local skill contract.
/// New domain skills (e.g. chess, custom apps/games) only need a single file implementing
/// `Skill` and one `.register(...)` call in `LocalDecisionEngine`.
pub trait Skill: Send + Sync {
    fn name(&self) -> &'static str;
    fn can_handle(&self, command: &str, foreground: &str) -> bool;
    fn execute(
        &self,
        command: &str,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome;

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

#[derive(Debug, Clone)]
pub struct StableUiResult {
    pub raw_xml: Option<String>,
    pub pruned: Option<PrunedUiTree>,
    pub matched_hint: bool,
    pub stabilized: bool,
    pub cancelled: bool,
    pub polls: usize,
}

pub fn sleep_cancellable_blocking(cancel: &CancelHandle, ms: u64) -> bool {
    let mut remaining = ms;
    while remaining > 0 {
        if cancel.is_cancelled() {
            return true;
        }
        let chunk = remaining.min(25);
        std::thread::sleep(Duration::from_millis(chunk));
        remaining = remaining.saturating_sub(chunk);
    }
    cancel.is_cancelled()
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn matches_any_hint(pruned: &PrunedUiTree, hints_lower: &[String]) -> bool {
    if hints_lower.is_empty() {
        return false;
    }
    pruned.elements.iter().any(|el| {
        let lbl = turkish_lower(&el.label);
        hints_lower.iter().any(|h| lbl == *h || lbl.contains(h.as_str()))
    })
}

/// Polls `dump_ui_xml` -> `prune_xml` every 300ms (capped at 3600ms) until either
/// a `target_hints` label appears on screen, two consecutive reads share the same
/// element count & content hash, or `cancel` is triggered.
pub fn wait_until_ui_stable(
    executor: &dyn DeviceExecutor,
    cancel: &CancelHandle,
    max_wait_ms: u64,
    target_hints: &[&str],
) -> StableUiResult {
    wait_until_ui_stable_with_interval(
        executor,
        cancel,
        max_wait_ms,
        UI_STABLE_POLL_INTERVAL_MS,
        target_hints,
    )
}

pub fn wait_until_ui_stable_with_interval(
    executor: &dyn DeviceExecutor,
    cancel: &CancelHandle,
    max_wait_ms: u64,
    poll_interval_ms: u64,
    target_hints: &[&str],
) -> StableUiResult {
    let capped_max = max_wait_ms.min(UI_STABLE_MAX_WAIT_MS);
    let hints_lower: Vec<String> = target_hints
        .iter()
        .map(|h| turkish_lower(h.trim()))
        .filter(|h| !h.is_empty())
        .collect();

    let start = Instant::now();
    let deadline = start + Duration::from_millis(capped_max);
    let mut last_sig: Option<(usize, u64)> = None;
    let mut last_raw: Option<String> = None;
    let mut last_pruned: Option<PrunedUiTree> = None;
    let mut polls = 0usize;

    loop {
        if cancel.is_cancelled() {
            return StableUiResult {
                raw_xml: last_raw,
                pruned: last_pruned,
                matched_hint: false,
                stabilized: false,
                cancelled: true,
                polls,
            };
        }

        polls += 1;
        if let Ok(raw) = executor.dump_ui_xml() {
            if let Ok(pruned) = prune_xml(&raw) {
                let sig = (pruned.element_count, fnv1a_64(pruned.text.as_bytes()));
                let hint_hit = matches_any_hint(&pruned, &hints_lower);
                let stable = last_sig == Some(sig);
                last_sig = Some(sig);
                last_raw = Some(raw);
                last_pruned = Some(pruned);

                if hint_hit || stable {
                    return StableUiResult {
                        raw_xml: last_raw,
                        pruned: last_pruned,
                        matched_hint: hint_hit,
                        stabilized: stable,
                        cancelled: false,
                        polls,
                    };
                }
            } else {
                last_raw = Some(raw);
            }
        }

        if capped_max == 0 || Instant::now() >= deadline {
            break;
        }
        let remaining = deadline
            .saturating_duration_since(Instant::now())
            .as_millis() as u64;
        let wait_ms = remaining.min(poll_interval_ms);
        if wait_ms == 0 {
            break;
        }
        if sleep_cancellable_blocking(cancel, wait_ms) {
            return StableUiResult {
                raw_xml: last_raw,
                pruned: last_pruned,
                matched_hint: false,
                stabilized: false,
                cancelled: true,
                polls,
            };
        }
    }

    StableUiResult {
        raw_xml: last_raw,
        pruned: last_pruned,
        matched_hint: false,
        stabilized: false,
        cancelled: false,
        polls,
    }
}

/// Turkish-aware lowercasing (maps `İ -> i`, `I -> ı`, strips stray U+0307 combining dot).
pub fn turkish_lower(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            'I' => out.push('ı'),
            'İ' => out.push('i'),
            'Ç' => out.push('ç'),
            'Ğ' => out.push('ğ'),
            'Ö' => out.push('ö'),
            'Ş' => out.push('ş'),
            'Ü' => out.push('ü'),
            '\u{0307}' => {}
            c => {
                for lc in c.to_lowercase() {
                    if lc != '\u{0307}' {
                        out.push(lc);
                    }
                }
            }
        }
    }
    out
}

/// Folds Turkish diacritics to ASCII equivalents for tolerant fuzzy matching.
pub fn turkish_ascii_fold(input: &str) -> String {
    turkish_lower(input)
        .chars()
        .map(|c| match c {
            'ç' => 'c',
            'ğ' => 'g',
            'ı' => 'i',
            'ö' => 'o',
            'ş' => 's',
            'ü' => 'u',
            other => other,
        })
        .collect()
}

/// Collapses whitespace, strips outer punctuation, and lowercases with Turkish rules.
pub fn normalize_command(command: &str) -> String {
    let trimmed = command
        .trim()
        .trim_end_matches(|c: char| matches!(c, '.' | '!' | '?' | ';'));
    turkish_lower(trimmed)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Detects multi-step/compound commands that should be routed to the LLM rather than
/// prematurely satisfied by a single-step 0-token local skill.
pub fn is_compound_command(norm: &str) -> bool {
    let padded = format!(" {norm} ");
    const CONNECTORS: &[&str] = &[
        " ve ",
        " sonra ",
        " ardından ",
        " ardindan ",
        " daha sonra ",
        " açıp ",
        " acip ",
        " girip ",
        " kapatıp ",
        " kapatip ",
        " tıklayıp ",
        " tiklayip ",
        " basıp ",
        " basip ",
        " yazıp ",
        " yazip ",
        " and then ",
        " then ",
    ];
    if CONNECTORS.iter().any(|c| padded.contains(c)) {
        return true;
    }
    // Comma separating clauses (outside quotes).
    let unquoted = !norm.starts_with('"') && !norm.starts_with('\'');
    unquoted && norm.contains(',')
}

/// Strips Turkish apostrophe case suffixes (e.g. `WhatsApp'ı` -> `WhatsApp`, `Tamam'a` -> `Tamam`)
/// and outer quotes.
pub fn strip_apostrophe_suffix(raw: &str) -> String {
    let cleaned = raw
        .trim()
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '“' | '”' | '‘' | '’' | '.' | '!' | '?'));
    for sep in ['\'', '’', '`'] {
        if let Some((head, tail)) = cleaned.rsplit_once(sep) {
            let tail_low = turkish_lower(tail);
            if !head.trim().is_empty()
                && tail_low.chars().count() <= 4
                && matches!(
                    tail_low.as_str(),
                    "ı" | "i" | "u" | "ü"
                        | "yı" | "yi" | "yu" | "yü"
                        | "a" | "e" | "ya" | "ye"
                        | "na" | "ne" | "nı" | "ni" | "nu" | "nü"
                        | "da" | "de" | "ta" | "te"
                        | "dan" | "den" | "tan" | "ten"
                        | "nda" | "nde" | "ndan" | "nden"
                )
            {
                return head.trim().to_string();
            }
        }
    }
    cleaned.to_string()
}

pub fn shell_escape_single_quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

pub fn percent_encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            b' ' => out.push_str("%20"),
            byte => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Well-known Android packages mapped from Turkish/English aliases (folded to ASCII lowercase).
/// Used by `AppControlSkill` (open/force-stop) and `PlayStoreSkill` (`market://details?id=...`).
const KNOWN_PACKAGES: &[(&[&str], &str)] = &[
    (&["whatsapp", "whats app", "watsap", "vatsap"], "com.whatsapp"),
    (&["youtube", "yt"], "com.google.android.youtube"),
    (&["youtube music", "yt music"], "com.google.android.apps.youtube.music"),
    (&["instagram", "insta"], "com.instagram.android"),
    (&["spotify"], "com.spotify.music"),
    (&["telegram"], "org.telegram.messenger"),
    (&["chrome", "google chrome"], "com.android.chrome"),
    (&["gmail", "e-posta", "eposta"], "com.google.android.gm"),
    (&["haritalar", "google haritalar", "maps", "google maps"], "com.google.android.apps.maps"),
    (&["ayarlar", "settings"], "com.android.settings"),
    (&["play store", "google play", "google play store", "playstore"], "com.android.vending"),
    (&["tiktok", "tik tok"], "com.zhiliaoapp.musically"),
    (&["twitter", "x"], "com.twitter.android"),
    (&["discord"], "com.discord"),
    (&["reddit"], "com.reddit.frontpage"),
    (&["netflix"], "com.netflix.mediaclient"),
    (&["sahibinden"], "com.sahibinden"),
    (&["trendyol"], "trendyol.com"),
    (&["hepsiburada"], "com.pozitron.hepsiburada"),
    (&["yemeksepeti", "yemek sepeti"], "com.inovel.app.yemeksepeti"),
    (&["getir"], "com.getir"),
    (&["e-devlet", "edevlet", "e devlet"], "tr.gov.turkiye.edevlet.kapisi"),
    (&["chatgpt", "chat gpt"], "com.openai.chatgpt"),
    (&["duolingo"], "com.duolingo"),
    (&["chess.com"], "com.chess"),
    (&["lichess"], "org.lichess.mobileapp"),
    (&["shizuku"], "moe.shizuku.privileged.api"),
    (&["whatsapp business"], "com.whatsapp.w4b"),
    (&["facebook"], "com.facebook.katana"),
    (&["messenger"], "com.facebook.orca"),
    (&["snapchat"], "com.snapchat.android"),
    (&["linkedin"], "com.linkedin.android"),
    (&["pinterest"], "com.pinterest"),
    (&["twitch"], "tv.twitch.android.app"),
    (&["amazon"], "com.amazon.mShop.android.shopping"),
    (&["steam"], "com.valvesoftware.android.steam.community"),
    (&["minecraft"], "com.mojang.minecraftpe"),
    (&["pubg", "pubg mobile"], "com.tencent.ig"),
    (&["brawl stars", "brawlstars"], "com.supercell.brawlstars"),
    (&["clash royale"], "com.supercell.clashroyale"),
    (&["clash of clans"], "com.supercell.clashofclans"),
];

/// Strips common attached Turkish accusative/possessive endings when matching known aliases
/// (e.g. "ayarları" -> "ayarlar", "whatsappı" -> "whatsapp", "youtubeu" -> "youtube").
pub fn strip_turkish_accusative_for_app(input: &str) -> String {
    let base = strip_apostrophe_suffix(input);
    let low = turkish_lower(&base);

    // Strip trailing helper nouns first.
    let without_noun = low
        .strip_suffix(" uygulamasını")
        .or_else(|| low.strip_suffix(" uygulamasini"))
        .or_else(|| low.strip_suffix(" uygulamayı"))
        .or_else(|| low.strip_suffix(" uygulamayi"))
        .or_else(|| low.strip_suffix(" uygulaması"))
        .or_else(|| low.strip_suffix(" uygulamasi"))
        .or_else(|| low.strip_suffix(" oyununu"))
        .or_else(|| low.strip_suffix(" app"))
        .unwrap_or(&low)
        .trim();

    let after_apo = strip_apostrophe_suffix(without_noun);
    let folded = turkish_ascii_fold(&after_apo);

    // Direct known match before stripping attached suffixes.
    if lookup_known_exact(&folded).is_some() {
        return after_apo;
    }

    // Common Turkish OEM app names with attached accusative suffixes.
    const COMMON_STEMS: &[(&str, &str)] = &[
        ("ayarlari", "ayarlar"),
        ("kamerayi", "kamera"),
        ("galeriyi", "galeri"),
        ("mesajlari", "mesajlar"),
        ("haritalari", "haritalar"),
        ("kronometreyi", "kronometre"),
        ("hesap makinesini", "hesap makinesi"),
        ("dosyalari", "dosyalar"),
        ("notlari", "notlar"),
        ("rehberi", "rehber"),
        ("tarayiciyi", "tarayıcı"),
        ("saati", "saat"),
        ("takvimi", "takvim"),
        ("muzigi", "müzik"),
        ("telefonu", "telefon"),
        ("kisileri", "kişiler"),
        ("fotograflari", "fotoğraflar"),
    ];
    for &(inflected, stem) in COMMON_STEMS {
        if folded == inflected {
            return stem.to_string();
        }
    }

    // Try stripping single-letter or y+vowel accusative if resulting stem matches a known app.
    for suf in ["yi", "yu", "ni", "nu", "i", "u"] {
        if let Some(stem) = folded.strip_suffix(suf) {
            if stem.len() >= 2 && lookup_known_exact(stem).is_some() {
                return stem.to_string();
            }
        }
    }

    after_apo
}

fn lookup_known_exact(folded: &str) -> Option<&'static str> {
    for &(aliases, pkg) in KNOWN_PACKAGES {
        if aliases.iter().any(|&a| a == folded) {
            return Some(pkg);
        }
    }
    None
}

/// Resolves a user-supplied app name (including Turkish suffixes) to a known Android package ID.
pub fn resolve_known_package(raw_name: &str) -> Option<&'static str> {
    let cleaned = strip_turkish_accusative_for_app(raw_name);
    let folded = turkish_ascii_fold(&cleaned);
    lookup_known_exact(&folded)
}

fn app_name_candidates(raw_name: &str) -> Vec<String> {
    let base = strip_turkish_accusative_for_app(raw_name);
    let mut cands = Vec::new();
    let push_unique = |list: &mut Vec<String>, s: String| {
        let trimmed = s.trim().to_string();
        if !trimmed.is_empty() && !list.iter().any(|x| x == &trimmed) {
            list.push(trimmed);
        }
    };

    push_unique(&mut cands, base.clone());
    let low = turkish_lower(&base);
    push_unique(&mut cands, low.clone());

    for suf in [
        "yi", "yu", "yı", "yü", "ni", "nu", "nı", "nü", "ya", "ye", "i", "u", "ı", "ü",
    ] {
        if let Some(stem) = low.strip_suffix(suf) {
            if stem.chars().count() >= 3 {
                push_unique(&mut cands, stem.to_string());
            }
        }
    }
    cands
}

/// Resolves an app name against the device's dynamic launcher app list (`(label, package)`).
/// Runs Turkish case-insensitive exact, folded exact, package exact, prefix, and unique substring matching.
pub fn resolve_installed_package<'a>(
    raw_name: &str,
    installed_apps: &'a [(String, String)],
) -> Option<&'a str> {
    if installed_apps.is_empty() {
        return None;
    }

    let cands = app_name_candidates(raw_name);
    let cand_pairs: Vec<(String, String)> = cands
        .iter()
        .map(|c| (turkish_lower(c), turkish_ascii_fold(c)))
        .collect();

    // 1) Exact Turkish lower match on label.
    for (c_tr, _) in &cand_pairs {
        if let Some((_, pkg)) = installed_apps
            .iter()
            .find(|(label, _)| turkish_lower(label.trim()) == *c_tr)
        {
            return Some(pkg.as_str());
        }
    }

    // 2) Exact ASCII-folded match on label.
    for (_, c_fold) in &cand_pairs {
        if let Some((_, pkg)) = installed_apps
            .iter()
            .find(|(label, _)| turkish_ascii_fold(label.trim()) == *c_fold)
        {
            return Some(pkg.as_str());
        }
    }

    // 3) Exact package name match.
    for c in &cands {
        if let Some((_, pkg)) = installed_apps
            .iter()
            .find(|(_, pkg)| pkg.eq_ignore_ascii_case(c))
        {
            return Some(pkg.as_str());
        }
    }

    // 4) Prefix / first-word match on folded label (prefer shortest label).
    for (_, c_fold) in &cand_pairs {
        if c_fold.len() < 3 {
            continue;
        }
        let prefix = format!("{c_fold} ");
        let mut matches: Vec<(&str, usize)> = installed_apps
            .iter()
            .filter_map(|(label, pkg)| {
                let lf = turkish_ascii_fold(label.trim());
                let first_word = lf.split_whitespace().next().unwrap_or("");
                if lf.starts_with(&prefix) || first_word == c_fold {
                    Some((pkg.as_str(), lf.len()))
                } else {
                    None
                }
            })
            .collect();
        if !matches.is_empty() {
            matches.sort_by_key(|&(_, len)| len);
            return Some(matches[0].0);
        }
    }

    // 5) Substring match on folded label (only when query >= 3 chars; prefer starts_with or shortest unique).
    for (_, c_fold) in &cand_pairs {
        if c_fold.len() < 3 {
            continue;
        }
        let mut matches: Vec<(&str, bool, usize)> = installed_apps
            .iter()
            .filter_map(|(label, pkg)| {
                let lf = turkish_ascii_fold(label.trim());
                if lf.contains(c_fold.as_str()) {
                    Some((pkg.as_str(), lf.starts_with(c_fold.as_str()), lf.len()))
                } else {
                    None
                }
            })
            .collect();
        if matches.len() == 1 {
            return Some(matches[0].0);
        }
        let prefix_hits: Vec<(&str, bool, usize)> =
            matches.iter().copied().filter(|m| m.1).collect();
        if !prefix_hits.is_empty() {
            matches = prefix_hits;
            matches.sort_by_key(|m| m.2);
            return Some(matches[0].0);
        }
    }

    None
}

/// Resolves an app name checking dynamic `installed_apps` FIRST, then falling back to `KNOWN_PACKAGES`.
pub fn resolve_app_package(raw_name: &str, installed_apps: &[(String, String)]) -> Option<String> {
    if let Some(pkg) = resolve_installed_package(raw_name, installed_apps) {
        return Some(pkg.to_string());
    }
    resolve_known_package(raw_name).map(ToString::to_string)
}

/// Turkish/ASCII folding normalizer for Layer 1–3 skills (`universal_intent`, `workflow_cache`, `routines`).
pub fn normalize_tr(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            'İ' | 'I' | 'ı' => out.push('i'),
            'ç' | 'Ç' => out.push('c'),
            'ğ' | 'Ğ' => out.push('g'),
            'ö' | 'Ö' => out.push('o'),
            'ş' | 'Ş' => out.push('s'),
            'ü' | 'Ü' => out.push('u'),
            '’' | '‘' | '`' => out.push('\''),
            c => {
                for lc in c.to_lowercase() {
                    if lc != '\u{0307}' {
                        out.push(lc);
                    }
                }
            }
        }
    }
    out
}

pub fn tokenize_tr(input: &str) -> Vec<String> {
    let norm = normalize_tr(input);
    norm.split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|t| !t.is_empty())
        .map(|t| match t.split_once('\'') {
            Some((stem, _)) if !stem.is_empty() => stem.to_string(),
            _ => t.to_string(),
        })
        .collect()
}

pub fn shell_single_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

pub fn url_encode(input: &str) -> String {
    percent_encode_query(input)
}

pub fn escape_android_input_text(text: &str) -> String {
    shell_single_quote(&text.replace(' ', "%s"))
}

pub fn is_valid_package_name(pkg: &str) -> bool {
    if pkg.is_empty() || pkg.len() > 255 || !pkg.contains('.') {
        return false;
    }
    pkg.split('.').all(|seg| {
        !seg.is_empty()
            && seg
                .chars()
                .next()
                .map(|c| c.is_ascii_alphabetic() || c == '_')
                .unwrap_or(false)
            && seg
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}
