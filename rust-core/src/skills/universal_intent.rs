use crate::bridge::{DeviceExecutor, StatusCallback};
use crate::skills::{
    normalize_tr, shell_single_quote, url_encode, Skill, SkillOutcome,
};

/// Parsed universal 0-token intent variants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UniversalIntent {
    /// Open Google search results for `query`.
    GoogleSearch { query: String },
    /// Open YouTube search results for `query`, or launch YouTube home when empty.
    YouTubeSearch { query: Option<String> },
    /// Open a direct web URL (`https://...`).
    OpenUrl { url: String },
    /// Media playback key dispatch (`85` play/pause, `87` next, `88` previous).
    MediaControl(MediaAction),
    /// Open Google Maps / default geo handler for a location query.
    MapsQuery { query: String },
    /// Quick WhatsApp intent.
    /// - If `phone_digits` is `Some`, opens `https://wa.me/<digits>?text=<msg>` safely.
    /// - If `phone_digits` is `None` (contact name), returns `PassToLlm` with an `İpucu:`
    ///   so the agent resolves the contact safely instead of messaging the wrong person.
    WhatsAppMessage {
        recipient: String,
        phone_digits: Option<String>,
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaAction {
    PlayPause,
    Next,
    Previous,
}

impl MediaAction {
    pub fn keyevent(self) -> u16 {
        match self {
            MediaAction::PlayPause => 85, // KEYCODE_MEDIA_PLAY_PAUSE
            MediaAction::Next => 87,      // KEYCODE_MEDIA_NEXT
            MediaAction::Previous => 88,  // KEYCODE_MEDIA_PREVIOUS
        }
    }

    pub fn media_session_cmd(self) -> &'static str {
        match self {
            MediaAction::PlayPause => "play-pause",
            MediaAction::Next => "next",
            MediaAction::Previous => "previous",
        }
    }

    pub fn label_tr(self) -> &'static str {
        match self {
            MediaAction::PlayPause => "Medya oynat/duraklat",
            MediaAction::Next => "Sonraki parça",
            MediaAction::Previous => "Önceki parça",
        }
    }
}

/// Layer 1: Universal Intent & Media Router (0 tokens, no per-app hardcoding).
#[derive(Debug, Default)]
pub struct UniversalIntentSkill {
    /// If true, prefer `cmd media_session dispatch <cmd>` with fallback to `input keyevent`.
    pub prefer_media_session: bool,
}

impl UniversalIntentSkill {
    pub fn new() -> Self {
        Self {
            prefer_media_session: true,
        }
    }

    /// Guardrail: returns `true` for deictic / on-screen / multi-step research queries
    /// that MUST be handled by the LLM rather than hijacked by a URL/search shortcut.
    ///
    /// Example rejected query:
    /// `"şuan açık olan web sitedeki en popüler mangayı bul"` -> `true` (PassToLlm).
    pub fn is_complex_or_onscreen_query(prompt: &str) -> bool {
        let n = normalize_tr(prompt);

        const COMPLEX_MARKERS: &[&str] = &[
            // On-screen / deictic context (Turkish + English)
            "suan acik",
            "su an acik",
            "acik olan",
            "ekrandaki",
            "ekranda",
            "buradaki",
            "bu sayfa",
            "bu site",
            "sitedeki",
            "sayfadaki",
            "currently open",
            "on screen",
            "on this page",
            "this website",
            "this site",
            // Multi-step research / reasoning / comparison
            "en populer",
            "en iyi",
            "karsilastir",
            "ozetle",
            "analiz et",
            "hangisi",
            "nasil yapilir",
            "neden",
            "listele",
            "fiyatini bul",
            "arastir",
            "most popular",
            "best ",
            "compare",
            "summarize",
            "analyze",
            "which one",
            "why ",
            "find the ",
            "how to",
        ];

        if COMPLEX_MARKERS.iter().any(|m| n.contains(m)) {
            return true;
        }

        // Also reject long multi-clause commands containing `ve sonra` / `then` / `ardindan`.
        let word_count = n.split_whitespace().count();
        let multi_step = n.contains("ve sonra")
            || n.contains("ardindan")
            || n.contains(" and then ")
            || n.contains(" then ");
        multi_step && word_count >= 5
    }

    /// Parses a Turkish or English natural-language prompt into a `UniversalIntent`.
    pub fn parse(prompt: &str) -> Option<UniversalIntent> {
        let trimmed = prompt.trim();
        if trimmed.is_empty() || Self::is_complex_or_onscreen_query(trimmed) {
            return None;
        }
        let norm = normalize_tr(trimmed);

        // 1. Media playback controls
        if let Some(action) = parse_media_action(&norm) {
            return Some(UniversalIntent::MediaControl(action));
        }

        // 2. Quick WhatsApp message: `"whatsapp'ta X'e Y yaz"` / `"send Y to X on whatsapp"`
        if let Some(intent) = parse_whatsapp(trimmed, &norm) {
            return Some(intent);
        }

        // 3. Maps / geo intent: `"haritalarda X'i aç"` / `"open X in maps"`
        if let Some(query) = parse_maps(trimmed, &norm) {
            return Some(UniversalIntent::MapsQuery { query });
        }

        // 4. YouTube search/open: `"youtube'da X ara"` / `"youtube'da X aç"` / `"search X on youtube"`
        if let Some(intent) = parse_youtube(trimmed, &norm) {
            return Some(intent);
        }

        // 5. Google search: `"google'da X ara"` / `"search X on google"`
        if let Some(query) = parse_google_search(trimmed, &norm) {
            return Some(UniversalIntent::GoogleSearch { query });
        }

        // 6. Direct site / URL open: `"X sitesini aç"` / `"open X.com"` / `"https://..."`
        if let Some(url) = parse_open_url(trimmed, &norm) {
            return Some(UniversalIntent::OpenUrl { url });
        }

        None
    }

    /// Builds the safe Shizuku shell command for an executable intent.
    /// Returns `None` if the intent requires LLM disambiguation (e.g. WhatsApp contact name).
    pub fn to_shell_command(&self, intent: &UniversalIntent) -> Option<String> {
        match intent {
            UniversalIntent::GoogleSearch { query } => {
                let url = format!("https://www.google.com/search?q={}", url_encode(query));
                Some(am_view_cmd(&url))
            }
            UniversalIntent::YouTubeSearch { query: Some(q) } => {
                let url = format!(
                    "https://www.youtube.com/results?search_query={}",
                    url_encode(q)
                );
                Some(am_view_cmd(&url))
            }
            UniversalIntent::YouTubeSearch { query: None } => {
                Some(am_view_cmd("https://www.youtube.com"))
            }
            UniversalIntent::OpenUrl { url } => {
                if !is_safe_http_url(url) {
                    return None;
                }
                Some(am_view_cmd(url))
            }
            UniversalIntent::MapsQuery { query } => {
                let url = format!("geo:0,0?q={}", url_encode(query));
                Some(am_view_cmd(&url))
            }
            UniversalIntent::WhatsAppMessage {
                phone_digits: Some(digits),
                message,
                ..
            } => {
                let url = format!(
                    "https://wa.me/{}?text={}",
                    digits,
                    url_encode(message)
                );
                Some(am_view_cmd(&url))
            }
            UniversalIntent::WhatsAppMessage {
                phone_digits: None, ..
            } => None,
            UniversalIntent::MediaControl(action) => {
                if self.prefer_media_session {
                    Some(format!(
                        "cmd media_session dispatch {}",
                        action.media_session_cmd()
                    ))
                } else {
                    Some(format!("input keyevent {}", action.keyevent()))
                }
            }
        }
    }
}

impl Skill for UniversalIntentSkill {
    fn name(&self) -> &'static str {
        "universal_intent"
    }

    fn can_handle(&self, command: &str, _foreground: &str) -> bool {
        Self::parse(command).is_some()
    }

    fn execute(
        &self,
        command: &str,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        let Some(intent) = Self::parse(command) else {
            return SkillOutcome::PassToLlm(None);
        };

        if let UniversalIntent::WhatsAppMessage {
            recipient,
            phone_digits: None,
            message,
        } = &intent
        {
            return SkillOutcome::PassToLlm(Some(format!(
                "İpucu: WhatsApp'ı açıp '{}' kişisini ara ve şu mesajı hazırla/gönder: \"{}\"",
                recipient, message
            )));
        }

        let Some(cmd) = self.to_shell_command(&intent) else {
            return SkillOutcome::PassToLlm(None);
        };

        callback.on_status(0, "skill", &summarize_intent(&intent));
        match executor.run_shell(&cmd) {
            Ok(_) => SkillOutcome::Handled(summarize_intent(&intent)),
            Err(primary_err) => {
                if let UniversalIntent::MediaControl(action) = intent {
                    if executor.press_key(action.keyevent() as i32).is_ok() {
                        return SkillOutcome::Handled(summarize_intent(&intent));
                    }
                }
                SkillOutcome::PassToLlm(Some(format!(
                    "İpucu: Yerel intent komutu başarısız oldu ({primary_err}); uygulamayı açıp adımları manuel tamamla."
                )))
            }
        }
    }
}

fn am_view_cmd(url: &str) -> String {
    format!(
        "am start -a android.intent.action.VIEW -d {}",
        shell_single_quote(url)
    )
}

fn is_safe_http_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://"))
        && !url.contains(char::is_whitespace)
        && !url.chars().any(|c| c.is_control())
}

fn summarize_intent(intent: &UniversalIntent) -> String {
    match intent {
        UniversalIntent::GoogleSearch { query } => format!("Google'da arandı: {query}"),
        UniversalIntent::YouTubeSearch { query: Some(q) } => {
            format!("YouTube'da arandı: {q}")
        }
        UniversalIntent::YouTubeSearch { query: None } => "YouTube açıldı".to_string(),
        UniversalIntent::OpenUrl { url } => format!("Site açıldı: {url}"),
        UniversalIntent::MediaControl(a) => a.label_tr().to_string(),
        UniversalIntent::MapsQuery { query } => format!("Haritalarda açıldı: {query}"),
        UniversalIntent::WhatsAppMessage { recipient, .. } => {
            format!("WhatsApp sohbeti hazırlandı: {recipient}")
        }
    }
}

// ---------------------------------------------------------------------------
// Intent Parsers (Turkish + English)
// ---------------------------------------------------------------------------

fn parse_media_action(norm: &str) -> Option<MediaAction> {
    const NEXT_PATTERNS: &[&str] = &[
        "sarkiyi gec",
        "sarki gec",
        "sonraki sarki",
        "sonraki parca",
        "bir sonraki sarki",
        "sonraki",
        "next song",
        "next track",
        "skip song",
        "skip track",
    ];
    const PREV_PATTERNS: &[&str] = &[
        "onceki sarki",
        "onceki parca",
        "bir onceki sarki",
        "sarkiyi geri al",
        "previous song",
        "previous track",
        "prev song",
    ];
    const PLAY_PAUSE_PATTERNS: &[&str] = &[
        "muzigi duraklat",
        "muzigi durdur",
        "sarkiyi duraklat",
        "sarkiyi durdur",
        "muzigi devam ettir",
        "sarkiyi devam ettir",
        "muzigi ac",
        "devam ettir",
        "duraklat",
        "pause music",
        "resume music",
        "play pause",
        "toggle music",
    ];

    // Exact or short phrase match to prevent false positives in long prompts.
    if norm.split_whitespace().count() > 5 {
        return None;
    }
    if NEXT_PATTERNS.iter().any(|p| norm == *p || norm.contains(p)) {
        return Some(MediaAction::Next);
    }
    if PREV_PATTERNS.iter().any(|p| norm == *p || norm.contains(p)) {
        return Some(MediaAction::Previous);
    }
    if PLAY_PAUSE_PATTERNS
        .iter()
        .any(|p| norm == *p || norm.contains(p))
    {
        return Some(MediaAction::PlayPause);
    }
    None
}

fn parse_google_search(orig: &str, norm: &str) -> Option<String> {
    // Turkish: "google'da X ara" / "googleda X ara"
    for prefix in &["google'da ", "googleda ", "google da "] {
        if let Some(rest_norm) = norm.strip_prefix(prefix) {
            for suffix in &[" ara", " arat", " aramasini yap", " search"] {
                if rest_norm.ends_with(suffix) {
                    let orig_tail = slice_by_char_offset(orig, prefix.chars().count());
                    let q = strip_suffix_ci(orig_tail.trim(), suffix).trim();
                    if !q.is_empty() {
                        return Some(q.to_string());
                    }
                }
            }
        }
    }

    // English: "search X on google" / "google X"
    if let Some(rest) = norm.strip_prefix("search ") {
        if rest.ends_with(" on google") {
            let tail = slice_by_char_offset(orig, "search ".chars().count());
            let q = strip_suffix_ci(tail.trim(), " on google").trim();
            if !q.is_empty() {
                return Some(q.to_string());
            }
        }
    }
    None
}

fn parse_youtube(orig: &str, norm: &str) -> Option<UniversalIntent> {
    // Turkish: "youtube'da X ara" / "youtube'da X ac"
    for prefix in &["youtube'da ", "youtubeda ", "youtube da "] {
        if norm.starts_with(prefix) {
            let orig_tail = slice_by_char_offset(orig, prefix.chars().count());
            let rest_norm = &norm[prefix.len()..];
            for suffix in &[" ara", " arat", " ac", " izle"] {
                if rest_norm.ends_with(suffix) {
                    let q = strip_suffix_ci(orig_tail.trim(), suffix).trim();
                    if !q.is_empty() {
                        return Some(UniversalIntent::YouTubeSearch {
                            query: Some(q.to_string()),
                        });
                    }
                }
            }
        }
    }

    // Standalone open
    if matches!(norm, "youtube ac" | "youtube'u ac" | "open youtube") {
        return None;
    }

    // English: "search X on youtube"
    if let Some(rest) = norm.strip_prefix("search ") {
        if rest.ends_with(" on youtube") {
            let tail = slice_by_char_offset(orig, "search ".chars().count());
            let q = strip_suffix_ci(tail.trim(), " on youtube").trim();
            if !q.is_empty() {
                return Some(UniversalIntent::YouTubeSearch {
                    query: Some(q.to_string()),
                });
            }
        }
    }

    None
}

fn parse_maps(orig: &str, norm: &str) -> Option<String> {
    // Turkish: "haritalarda X'i ac" / "haritada X ara"
    for prefix in &["haritalarda ", "haritada ", "google maps'te ", "mapste "] {
        if norm.starts_with(prefix) {
            let orig_tail = slice_by_char_offset(orig, prefix.chars().count());
            let rest_norm = &norm[prefix.len()..];
            for suffix in &[" ac", " goster", " ara", " bul"] {
                if rest_norm.ends_with(suffix) {
                    let raw_q = strip_suffix_ci(orig_tail.trim(), suffix).trim();
                    let cleaned = strip_turkish_accusative_apostrophe(raw_q);
                    if !cleaned.is_empty() {
                        return Some(cleaned);
                    }
                }
            }
        }
    }

    // English: "open X in maps" / "find X on maps"
    for prefix in &["open ", "find "] {
        if norm.starts_with(prefix) {
            for suffix in &[" in maps", " on maps", " in google maps"] {
                if norm.ends_with(suffix) {
                    let tail = slice_by_char_offset(orig, prefix.chars().count());
                    let q = strip_suffix_ci(tail.trim(), suffix).trim();
                    if !q.is_empty() {
                        return Some(q.to_string());
                    }
                }
            }
        }
    }
    None
}

fn parse_whatsapp(orig: &str, norm: &str) -> Option<UniversalIntent> {
    // Turkish: "whatsapp'ta X'e Y yaz" / "whatsappta X e Y gonder"
    for prefix in &["whatsapp'ta ", "whatsapp'tan ", "whatsappta ", "whatsapptan ", "whatsapp ta ", "whatsapp tan "] {
        if norm.starts_with(prefix) {
            let orig_tail = slice_by_char_offset(orig, prefix.chars().count());
            let tail_trim = orig_tail.trim();
            let tail_norm = normalize_tr(tail_trim);
            let verb_suffix = [" yaz", " gonder", " mesaj at"]
                .into_iter()
                .find(|s| tail_norm.ends_with(s))?;
            let body = strip_suffix_ci(tail_trim, verb_suffix).trim();

            // Split first token (recipient) and rest (message).
            let (raw_recipient, message) = body.split_once(char::is_whitespace)?;
            let recipient = strip_turkish_dative_apostrophe(raw_recipient.trim());
            let msg = message.trim();
            if recipient.is_empty() || msg.is_empty() {
                return None;
            }
            let phone_digits = extract_phone_digits(&recipient);
            return Some(UniversalIntent::WhatsAppMessage {
                recipient,
                phone_digits,
                message: msg.to_string(),
            });
        }
    }
    None
}

fn parse_open_url(orig: &str, norm: &str) -> Option<String> {
    let trimmed = orig.trim();

    // Case A: explicit http(s) URL
    if is_safe_http_url(trimmed) {
        return Some(trimmed.to_string());
    }

    // Case B: Turkish `"X sitesini aç"` / `"X'i aç"` (domain-like)
    for suffix in &[" sitesini ac", " sitesine git", " sayfasini ac"] {
        if norm.ends_with(suffix) {
            let target = strip_suffix_ci(trimmed, suffix).trim();
            return normalize_domain_to_url(target);
        }
    }

    // Case C: English `"open example.com"`
    if let Some(rest) = norm.strip_prefix("open ") {
        if rest.split_whitespace().count() == 1 && rest.contains('.') {
            let target = slice_by_char_offset(trimmed, "open ".chars().count()).trim();
            return normalize_domain_to_url(target);
        }
    }

    None
}

fn normalize_domain_to_url(raw: &str) -> Option<String> {
    let cleaned = raw.trim_matches(|c: char| c == '"' || c == '\'' || c.is_whitespace());
    if cleaned.is_empty() || cleaned.contains(char::is_whitespace) {
        return None;
    }
    let candidate = if cleaned.starts_with("http://") || cleaned.starts_with("https://") {
        cleaned.to_string()
    } else if cleaned.contains('.') {
        format!("https://{cleaned}")
    } else {
        // Bare word like "reddit" -> "https://reddit.com"
        let ascii_slug = normalize_tr(cleaned);
        if ascii_slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            format!("https://{ascii_slug}.com")
        } else {
            return None;
        }
    };
    if is_safe_http_url(&candidate) {
        Some(candidate)
    } else {
        None
    }
}

/// If the recipient is a phone number (e.g. `+905551234567`, `05551234567`),
/// returns digits-only E.164-friendly string for `wa.me`.
fn extract_phone_digits(recipient: &str) -> Option<String> {
    let digits: String = recipient.chars().filter(|c| c.is_ascii_digit()).collect();
    let only_phone_chars = recipient
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '(' | ')' | ' '));
    if only_phone_chars && (10..=15).contains(&digits.len()) {
        if digits.len() == 11 && digits.starts_with('0') {
            // Turkish national mobile format -> international 90...
            Some(format!("90{}", &digits[1..]))
        } else {
            Some(digits)
        }
    } else {
        None
    }
}

fn slice_by_char_offset(s: &str, char_offset: usize) -> &str {
    match s.char_indices().nth(char_offset) {
        Some((byte_idx, _)) => &s[byte_idx..],
        None => "",
    }
}

fn strip_suffix_ci<'a>(orig: &'a str, normalized_suffix: &str) -> &'a str {
    let suffix_chars = normalized_suffix.chars().count();
    let orig_chars = orig.chars().count();
    if orig_chars < suffix_chars {
        return orig;
    }
    let keep = orig_chars - suffix_chars;
    match orig.char_indices().nth(keep) {
        Some((byte_idx, _)) => {
            if normalize_tr(&orig[byte_idx..]) == normalized_suffix {
                &orig[..byte_idx]
            } else {
                orig
            }
        }
        None => orig,
    }
}

fn strip_turkish_dative_apostrophe(s: &str) -> String {
    match s.rsplit_once('\'') {
        Some((stem, suf))
            if matches!(normalize_tr(suf).as_str(), "e" | "a" | "ye" | "ya")
                && !stem.is_empty() =>
        {
            stem.to_string()
        }
        _ => s.to_string(),
    }
}

fn strip_turkish_accusative_apostrophe(s: &str) -> String {
    match s.rsplit_once('\'') {
        Some((stem, suf))
            if matches!(
                normalize_tr(suf).as_str(),
                "i" | "u" | "yi" | "yu" | "ni" | "nu"
            ) && !stem.is_empty() =>
        {
            stem.to_string()
        }
        _ => s.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MockExec {
        cmds: Mutex<Vec<String>>,
        keys: Mutex<Vec<i32>>,
        fail_first: Mutex<bool>,
    }

    impl DeviceExecutor for MockExec {
        fn get_foreground_app(&self) -> Result<String, String> { Ok(String::new()) }
        fn dump_ui_xml(&self) -> Result<String, String> { Ok(String::new()) }
        fn take_screenshot_png(&self) -> Result<Vec<u8>, String> { Ok(vec![]) }
        fn tap(&self, _x: i32, _y: i32) -> Result<String, String> { Ok("ok".into()) }
        fn long_press(&self, _x: i32, _y: i32, _ms: u32) -> Result<String, String> { Ok("ok".into()) }
        fn swipe(&self, _x1: i32, _y1: i32, _x2: i32, _y2: i32, _ms: u32) -> Result<String, String> { Ok("ok".into()) }
        fn type_text(&self, _text: &str) -> Result<String, String> { Ok("ok".into()) }
        fn press_key(&self, keycode: i32) -> Result<String, String> {
            self.keys.lock().unwrap().push(keycode);
            Ok("ok".into())
        }
        fn open_app(&self, _p: &str) -> Result<String, String> { Ok("ok".into()) }
        fn run_shell(&self, cmd: &str) -> Result<String, String> {
            self.cmds.lock().unwrap().push(cmd.to_string());
            let mut fail = self.fail_first.lock().unwrap();
            if *fail {
                *fail = false;
                return Err("media_session unavailable".into());
            }
            Ok("ok".into())
        }
        fn ask_user(&self, _q: &str) -> Result<String, String> { Ok("Evet".into()) }
    }

    struct NoopCb;
    impl StatusCallback for NoopCb {
        fn on_status(&self, _step: u32, _phase: &str, _message: &str) {}
        fn on_finished(&self, _summary: &str) {}
        fn on_error(&self, _error: &str) {}
    }

    #[test]
    fn parses_google_youtube_url_maps_media_and_whatsapp_phone() {
        let skill = UniversalIntentSkill::new();
        let ex = MockExec::default();

        assert!(matches!(
            skill.execute("Google'da hava durumu ara", &ex, &NoopCb),
            SkillOutcome::Handled(_)
        ));
        assert!(ex.cmds.lock().unwrap().last().unwrap().contains("google.com/search?q=hava%20durumu"));

        assert!(matches!(
            skill.execute("YouTube'da lofi müzik aç", &ex, &NoopCb),
            SkillOutcome::Handled(_)
        ));
        assert!(ex.cmds.lock().unwrap().last().unwrap().contains("youtube.com/results?search_query="));

        assert!(matches!(
            skill.execute("rust-lang.org sitesini aç", &ex, &NoopCb),
            SkillOutcome::Handled(_)
        ));
        assert!(ex.cmds.lock().unwrap().last().unwrap().contains("https://rust-lang.org"));

        assert!(matches!(
            skill.execute("Haritada Kadıköy göster", &ex, &NoopCb),
            SkillOutcome::Handled(_)
        ));
        assert!(ex.cmds.lock().unwrap().last().unwrap().contains("geo:0,0?q="));

        assert!(matches!(
            skill.execute("müziği durdur", &ex, &NoopCb),
            SkillOutcome::Handled(_)
        ));

        assert!(matches!(
            skill.execute("WhatsApp'ta 05551234567'e selam yaz", &ex, &NoopCb),
            SkillOutcome::Handled(_)
        ));
        assert!(ex.cmds.lock().unwrap().last().unwrap().contains("https://wa.me/905551234567"));
    }

    #[test]
    fn guards_existing_skills_and_complex_queries() {
        assert!(UniversalIntentSkill::parse("kedi videosu ara").is_none());
        assert!(UniversalIntentSkill::parse("WhatsApp'ı aç").is_none());
        assert!(UniversalIntentSkill::parse("YouTube'u aç").is_none());
        assert!(UniversalIntentSkill::parse("Play Store'da satranç ara").is_none());
        assert!(UniversalIntentSkill::parse("ekrandaki en ucuz ürünü bul").is_none());
        assert!(UniversalIntentSkill::parse("javascript:alert(1) aç").is_none());
    }

    #[test]
    fn whatsapp_contact_name_passes_to_llm_with_hint() {
        let skill = UniversalIntentSkill::new();
        let ex = MockExec::default();
        match skill.execute("WhatsApp'ta Ahmet'e yoldayım yaz", &ex, &NoopCb) {
            SkillOutcome::PassToLlm(Some(hint)) => assert!(hint.contains("Ahmet")),
            other => panic!("expected PassToLlm with hint, got {other:?}"),
        }
        assert!(ex.cmds.lock().unwrap().is_empty());
    }

    #[test]
    fn media_control_falls_back_to_keyevent() {
        let skill = UniversalIntentSkill::new();
        let ex = MockExec { fail_first: Mutex::new(true), ..Default::default() };
        assert!(matches!(
            skill.execute("sonraki şarkı", &ex, &NoopCb),
            SkillOutcome::Handled(_)
        ));
        assert_eq!(*ex.keys.lock().unwrap(), vec![87]);
    }
}
