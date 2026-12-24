pub mod app_control;
pub mod direct_tap;
pub mod play_store;
pub mod system_control;

use crate::bridge::{DeviceExecutor, StatusCallback};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillOutcome {
    /// Command was completely solved locally with 0 LLM tokens.
    Handled(String),
    /// Could not be fully handled locally; pass to LLM with an optional short hint.
    PassToLlm(Option<String>),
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
