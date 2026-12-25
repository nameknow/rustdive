use std::sync::Arc;

use crate::bridge::{CancelHandle, DeviceExecutor, StatusCallback};
use crate::skills::app_control::AppControlSkill;
use crate::skills::chess::ChessSkill;
use crate::skills::direct_tap::DirectTapSkill;
use crate::skills::play_store::PlayStoreSkill;
use crate::skills::routines::RoutinesSkill;
use crate::skills::stockfish_uci::StockfishChessSkill;
use crate::skills::system_control::SystemControlSkill;
use crate::skills::universal_intent::UniversalIntentSkill;
use crate::skills::workflow_cache::WorkflowCacheSkill;
use crate::skills::{
    sleep_cancellable_blocking, turkish_lower, wait_until_ui_stable_with_interval, Skill,
    SkillContext, SkillOutcome, UI_STABLE_POLL_INTERVAL_MS,
};

const DEFAULT_STEP_WAIT_MS: u64 = 1200;
const MAX_CHAINED_CLAUSES: usize = 6;

/// Splits a compound Turkish/English command into sequential sub-clauses outside quotes.
/// Returns a single-element slice if the command contains conditional/contrastive keywords
/// where blindly chaining local actions could be unsafe.
pub fn split_compound_clauses(command: &str) -> Vec<String> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let chars: Vec<char> = trimmed.chars().collect();
    let mut in_quote: Option<char> = None;
    let mut unquoted_lower = String::with_capacity(trimmed.len());
    for (i, &ch) in chars.iter().enumerate() {
        match in_quote {
            Some(q) => {
                if ch == q {
                    in_quote = None;
                }
                unquoted_lower.push(' ');
            }
            None => {
                if ch == '"' && i == 0 || ch == '"' {
                    in_quote = Some('"');
                    unquoted_lower.push(' ');
                } else {
                    unquoted_lower.push_str(&turkish_lower(&ch.to_string()));
                }
            }
        }
    }
    let padded_check = format!(" {unquoted_lower} ");
    const RISKY_KEYWORDS: &[&str] = &[
        " eğer ",
        " eger ",
        " yoksa ",
        " değilse ",
        " degilse ",
        " ama ",
        " fakat ",
        " ancak ",
        " if ",
        " unless ",
        " otherwise ",
        " but ",
    ];
    if RISKY_KEYWORDS.iter().any(|kw| padded_check.contains(kw)) {
        return vec![trimmed.to_string()];
    }

    const SEPARATORS: &[&str] = &[
        " daha sonra ",
        " ardından ",
        " ardindan ",
        " and then ",
        " sonra ",
        " then ",
        " ve ",
        ", ",
    ];

    let mut clauses: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut idx = 0usize;
    let mut quote_char: Option<char> = None;
    let lower_chars: Vec<(usize, char)> = {
        let mut v = Vec::with_capacity(chars.len());
        for (i, &c) in chars.iter().enumerate() {
            let lc = turkish_lower(&c.to_string()).chars().next().unwrap_or(c);
            v.push((i, lc));
        }
        v
    };

    while idx < chars.len() {
        let ch = chars[idx];
        if let Some(q) = quote_char {
            current.push(ch);
            if ch == q {
                quote_char = None;
            }
            idx += 1;
            continue;
        }
        if ch == '"' {
            quote_char = Some('"');
            current.push(ch);
            idx += 1;
            continue;
        }

        let mut matched_len: Option<usize> = None;
        for sep in SEPARATORS {
            let sep_chars: Vec<char> = sep.chars().collect();
            if idx + sep_chars.len() <= lower_chars.len()
                && sep_chars
                    .iter()
                    .enumerate()
                    .all(|(k, &sc)| lower_chars[idx + k].1 == sc)
            {
                matched_len = Some(sep_chars.len());
                break;
            }
        }

        if let Some(len) = matched_len {
            let piece = current.trim().trim_end_matches(',').trim().to_string();
            if !piece.is_empty() {
                clauses.push(piece);
            }
            current.clear();
            idx += len;
        } else {
            current.push(ch);
            idx += 1;
        }
    }

    let tail = current.trim().trim_end_matches(',').trim().to_string();
    if !tail.is_empty() {
        clauses.push(tail);
    }

    if clauses.is_empty() {
        vec![trimmed.to_string()]
    } else {
        clauses
    }
}

/// Runs registered 0-token local skills before any LLM API call.
/// To add a new skill (e.g. chess or a custom app skill), implement `Skill`
/// in `src/skills/<name>.rs` and register it in `default_registry()` or via `register()`.
pub struct LocalDecisionEngine {
    skills: Vec<Box<dyn Skill>>,
    installed_apps: Arc<Vec<(String, String)>>,
    step_wait_ms: u64,
    step_poll_ms: u64,
}

impl LocalDecisionEngine {
    /// Creates an empty engine (useful for isolated LLM-loop unit tests or custom registries).
    pub fn empty() -> Self {
        Self {
            skills: Vec::new(),
            installed_apps: Arc::new(Vec::new()),
            step_wait_ms: DEFAULT_STEP_WAIT_MS,
            step_poll_ms: UI_STABLE_POLL_INTERVAL_MS,
        }
    }

    /// Creates the default production skill registry ordered by specificity.
    pub fn default_registry() -> Self {
        Self::with_runtime_paths(Vec::new(), None, None)
    }

    /// Creates the default production registry seeded with the device's launcher app list.
    pub fn with_installed_apps(installed_apps: Vec<(String, String)>) -> Self {
        Self::with_runtime_paths(installed_apps, None, None)
    }

    /// Creates the full v0.5.0 production skill registry with optional Stockfish 19 binary path
    /// and local app data directory (for `routines.json` and `workflow_cache.json`).
    pub fn with_runtime_paths(
        installed_apps: Vec<(String, String)>,
        stockfish_path: Option<String>,
        data_dir: Option<String>,
    ) -> Self {
        let apps = Arc::new(installed_apps);
        let mut engine = Self {
            skills: Vec::new(),
            installed_apps: Arc::clone(&apps),
            step_wait_ms: DEFAULT_STEP_WAIT_MS,
            step_poll_ms: UI_STABLE_POLL_INTERVAL_MS,
        };
        engine.register(Box::new(RoutinesSkill::from_data_dir(data_dir.as_deref())));
        engine.register(Box::new(WorkflowCacheSkill::from_data_dir(
            data_dir.as_deref(),
            0.72,
        )));
        if let Some(sf_path) = stockfish_path.filter(|p| !p.trim().is_empty()) {
            engine.register(Box::new(StockfishChessSkill::new(sf_path)));
        }
        engine.register(Box::new(ChessSkill::new()));
        engine.register(Box::new(PlayStoreSkill::new()));
        engine.register(Box::new(UniversalIntentSkill::new()));
        engine.register(Box::new(SystemControlSkill));
        engine.register(Box::new(AppControlSkill::with_installed_apps(apps)));
        engine.register(Box::new(DirectTapSkill));
        engine
    }

    pub fn with_step_wait(mut self, max_wait_ms: u64, poll_ms: u64) -> Self {
        self.step_wait_ms = max_wait_ms;
        self.step_poll_ms = poll_ms;
        self
    }

    /// Registers an additional `Skill` at the end of the dispatch pipeline.
    pub fn register(&mut self, skill: Box<dyn Skill>) {
        self.skills.push(skill);
    }

    /// Prepends a high-priority `Skill` ahead of the built-in skills (e.g. foreground-specific skills).
    pub fn register_front(&mut self, skill: Box<dyn Skill>) {
        self.skills.insert(0, skill);
    }

    pub fn skill_names(&self) -> Vec<&'static str> {
        self.skills.iter().map(|s| s.name()).collect()
    }

    fn find_matching_skill(&self, command: &str, foreground: &str) -> Option<&dyn Skill> {
        self.skills
            .iter()
            .find(|s| s.can_handle(command, foreground))
            .map(|s| s.as_ref())
    }

    pub fn try_execute(
        &self,
        command: &str,
        foreground: &str,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        let cancel = CancelHandle::new();
        self.try_execute_with_cancel(command, foreground, &cancel, executor, callback)
    }

    /// Evaluates single or chained compound commands locally before touching the LLM API.
    /// If every clause is resolved locally, returns `SkillOutcome::Handled` (0 tokens).
    /// If a later clause fails or needs the LLM, returns `SkillOutcome::PassToLlm` carrying
    /// a concise `İpucu` summarizing already-completed local steps and the remaining work.
    pub fn try_execute_with_cancel(
        &self,
        command: &str,
        foreground: &str,
        cancel: &CancelHandle,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        let clauses = split_compound_clauses(command);
        if clauses.is_empty() {
            return SkillOutcome::PassToLlm(None);
        }

        if clauses.len() == 1 || clauses.len() > MAX_CHAINED_CLAUSES {
            let ctx = SkillContext {
                foreground,
                cancel,
                installed_apps: self.installed_apps.as_slice(),
            };
            if let Some(skill) = self.find_matching_skill(command, foreground) {
                return skill.execute_with_context(command, &ctx, executor, callback);
            }
            return SkillOutcome::PassToLlm(None);
        }

        // Prevent mis-splitting non-compound commands like "Tom ve Jerry indir".
        if self.find_matching_skill(&clauses[0], foreground).is_none() {
            if let Some(skill) = self.find_matching_skill(command, foreground) {
                let ctx = SkillContext {
                    foreground,
                    cancel,
                    installed_apps: self.installed_apps.as_slice(),
                };
                return skill.execute_with_context(command, &ctx, executor, callback);
            }
            return SkillOutcome::PassToLlm(None);
        }

        let mut completed: Vec<String> = Vec::new();
        let mut current_fg = foreground.to_string();

        for idx in 0..clauses.len() {
            if cancel.is_cancelled() {
                return SkillOutcome::PassToLlm(None);
            }
            let clause = &clauses[idx];
            let Some(skill) = self.find_matching_skill(clause, &current_fg) else {
                let remaining = clauses[idx..].join(" ve ");
                if completed.is_empty() {
                    return SkillOutcome::PassToLlm(None);
                }
                return SkillOutcome::PassToLlm(Some(format!(
                    "Yerel olarak tamamlandı: {}. Kalan görev: {remaining}",
                    completed.join("; ")
                )));
            };

            let skill_name = skill.name();
            let ctx = SkillContext {
                foreground: &current_fg,
                cancel,
                installed_apps: self.installed_apps.as_slice(),
            };
            match skill.execute_with_context(clause, &ctx, executor, callback) {
                SkillOutcome::Handled(summary) => {
                    completed.push(summary);
                    if idx + 1 < clauses.len() {
                        if matches!(skill_name, "app_control" | "play_store") {
                            if let Ok(fg) = executor.get_foreground_app() {
                                if !fg.trim().is_empty() {
                                    current_fg = fg.trim().to_string();
                                }
                            }
                        }
                        if self.step_wait_ms > 0 {
                            let next_needs_ui = self
                                .find_matching_skill(&clauses[idx + 1], &current_fg)
                                .map(|ns| {
                                    matches!(
                                        ns.name(),
                                        "direct_tap"
                                            | "play_store"
                                            | "chess"
                                            | "stockfish_chess"
                                            | "workflow_cache"
                                    )
                                })
                                .unwrap_or(false);
                            if next_needs_ui {
                                let res = wait_until_ui_stable_with_interval(
                                    executor,
                                    cancel,
                                    self.step_wait_ms,
                                    self.step_poll_ms,
                                    &[],
                                );
                                if res.cancelled {
                                    return SkillOutcome::PassToLlm(None);
                                }
                            } else if sleep_cancellable_blocking(cancel, 150) {
                                return SkillOutcome::PassToLlm(None);
                            }
                        }
                    }
                }
                SkillOutcome::PassToLlm(hint) => {
                    let mut parts = Vec::new();
                    if !completed.is_empty() {
                        parts.push(format!("Yerel olarak tamamlandı: {}.", completed.join("; ")));
                    }
                    if let Some(h) = hint.filter(|s| !s.trim().is_empty()) {
                        parts.push(h);
                    }
                    if idx + 1 < clauses.len() {
                        parts.push(format!("Kalan görev: {}", clauses[idx + 1..].join(" ve ")));
                    }
                    let combined = if parts.is_empty() {
                        None
                    } else {
                        Some(parts.join(" "))
                    };
                    return SkillOutcome::PassToLlm(combined);
                }
            }
        }

        SkillOutcome::Handled(completed.join(" · "))
    }
}

impl Default for LocalDecisionEngine {
    fn default() -> Self {
        Self::default_registry()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::wait_until_ui_stable_with_interval;
    use std::sync::Mutex;
    use std::time::Duration;

    #[derive(Default)]
    struct TestExecutor {
        log: Mutex<Vec<String>>,
        xml: Mutex<String>,
        xml_seq: Mutex<Vec<String>>,
        foreground: Mutex<String>,
        shell_reply: Mutex<String>,
    }

    impl DeviceExecutor for TestExecutor {
        fn get_foreground_app(&self) -> Result<String, String> {
            let fg = self.foreground.lock().unwrap().clone();
            Ok(if fg.is_empty() {
                "com.android.launcher3/.Launcher".to_string()
            } else {
                fg
            })
        }
        fn dump_ui_xml(&self) -> Result<String, String> {
            self.log.lock().unwrap().push("dump_ui_xml".to_string());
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
            self.log.lock().unwrap().push(format!("tap:{x},{y}"));
            Ok("ok".to_string())
        }
        fn long_press(&self, x: i32, y: i32, ms: u32) -> Result<String, String> {
            self.log.lock().unwrap().push(format!("long_press:{x},{y},{ms}"));
            Ok("ok".to_string())
        }
        fn swipe(&self, x1: i32, y1: i32, x2: i32, y2: i32, ms: u32) -> Result<String, String> {
            self.log.lock().unwrap().push(format!("swipe:{x1},{y1},{x2},{y2},{ms}"));
            Ok("ok".to_string())
        }
        fn type_text(&self, text: &str) -> Result<String, String> {
            self.log.lock().unwrap().push(format!("type_text:{text}"));
            Ok("ok".to_string())
        }
        fn press_key(&self, keycode: i32) -> Result<String, String> {
            self.log.lock().unwrap().push(format!("press_key:{keycode}"));
            Ok("ok".to_string())
        }
        fn open_app(&self, package_or_name: &str) -> Result<String, String> {
            self.log.lock().unwrap().push(format!("open_app:{package_or_name}"));
            Ok("ok".to_string())
        }
        fn run_shell(&self, command: &str) -> Result<String, String> {
            self.log.lock().unwrap().push(format!("run_shell:{command}"));
            Ok(self.shell_reply.lock().unwrap().clone())
        }
        fn ask_user(&self, _question: &str) -> Result<String, String> {
            Ok("Evet".to_string())
        }
    }

    struct NoopCallback;
    impl StatusCallback for NoopCallback {
        fn on_status(&self, _step: u32, _phase: &str, _message: &str) {}
        fn on_finished(&self, _summary: &str) {}
        fn on_error(&self, _error: &str) {}
    }

    fn fast_engine() -> LocalDecisionEngine {
        fast_engine_with_apps(Vec::new())
    }

    fn fast_engine_with_apps(apps: Vec<(String, String)>) -> LocalDecisionEngine {
        let apps_arc = Arc::new(apps);
        let mut engine = LocalDecisionEngine {
            skills: Vec::new(),
            installed_apps: Arc::clone(&apps_arc),
            step_wait_ms: 0,
            step_poll_ms: 0,
        };
        engine.register(Box::new(PlayStoreSkill::with_wait(Duration::ZERO)));
        engine.register(Box::new(UniversalIntentSkill::new()));
        engine.register(Box::new(SystemControlSkill));
        engine.register(Box::new(AppControlSkill::with_installed_apps(apps_arc)));
        engine.register(Box::new(DirectTapSkill));
        engine
    }

    #[test]
    fn app_control_opens_and_closes_apps_with_turkish_suffixes() {
        let engine = fast_engine();
        let ex = TestExecutor::default();

        let res = engine.try_execute("WhatsApp'ı aç", "", &ex, &NoopCallback);
        assert!(matches!(res, SkillOutcome::Handled(_)));
        assert_eq!(ex.log.lock().unwrap().as_slice(), &["open_app:com.whatsapp"]);

        ex.log.lock().unwrap().clear();
        let res = engine.try_execute("Ayarları aç", "", &ex, &NoopCallback);
        assert!(matches!(res, SkillOutcome::Handled(_)));
        assert_eq!(ex.log.lock().unwrap().as_slice(), &["open_app:com.android.settings"]);

        ex.log.lock().unwrap().clear();
        let res = engine.try_execute("YouTube'u kapat", "", &ex, &NoopCallback);
        assert!(matches!(res, SkillOutcome::Handled(_)));
        assert_eq!(
            ex.log.lock().unwrap().as_slice(),
            &["run_shell:am force-stop 'com.google.android.youtube'"]
        );

        // Chained partial command runs the first local clause and hands off the remaining part with hint.
        ex.log.lock().unwrap().clear();
        let res = engine.try_execute("YouTube'u aç ve kedi videosu ara", "", &ex, &NoopCallback);
        match res {
            SkillOutcome::PassToLlm(Some(hint)) => {
                assert!(hint.contains("Yerel olarak tamamlandı"), "got: {hint}");
                assert!(hint.contains("kedi videosu ara"), "got: {hint}");
            }
            other => panic!("expected PassToLlm(Some), got {other:?}"),
        }
        assert_eq!(
            ex.log.lock().unwrap().as_slice(),
            &["open_app:com.google.android.youtube"]
        );
    }

    #[test]
    fn dynamic_installed_apps_take_priority_for_open_and_close() {
        let engine = fast_engine_with_apps(vec![
            ("Garanti BBVA".to_string(), "com.garanti.cepsubes".to_string()),
            ("İşCep".to_string(), "com.pozitron.iscep".to_string()),
            ("e-Devlet".to_string(), "tr.gov.turkiye.edevlet.kapisi".to_string()),
            ("Özel WhatsApp".to_string(), "com.custom.whatsapp".to_string()),
        ]);
        let ex = TestExecutor::default();

        assert!(matches!(
            engine.try_execute("Garanti'yi aç", "", &ex, &NoopCallback),
            SkillOutcome::Handled(_)
        ));
        assert_eq!(ex.log.lock().unwrap().as_slice(), &["open_app:com.garanti.cepsubes"]);

        ex.log.lock().unwrap().clear();
        assert!(matches!(
            engine.try_execute("işcep kapat", "", &ex, &NoopCallback),
            SkillOutcome::Handled(_)
        ));
        assert_eq!(
            ex.log.lock().unwrap().as_slice(),
            &["run_shell:am force-stop 'com.pozitron.iscep'"]
        );

        ex.log.lock().unwrap().clear();
        assert!(matches!(
            engine.try_execute("e-devleti aç", "", &ex, &NoopCallback),
            SkillOutcome::Handled(_)
        ));
        assert_eq!(
            ex.log.lock().unwrap().as_slice(),
            &["open_app:tr.gov.turkiye.edevlet.kapisi"]
        );
    }

    #[test]
    fn chained_compound_commands_run_locally_or_fall_back_safely() {
        let engine = fast_engine();
        let ex = TestExecutor::default();

        // Full 0-token chained execution
        let res = engine.try_execute("Wi-Fi'yi kapat ve parlaklığı %50 yap", "", &ex, &NoopCallback);
        match res {
            SkillOutcome::Handled(s) => {
                assert!(s.contains("Wi-Fi kapatıldı"), "got: {s}");
                assert!(s.contains("%50"), "got: {s}");
            }
            other => panic!("expected Handled, got {other:?}"),
        }
        let log = ex.log.lock().unwrap().clone();
        assert!(log.iter().any(|l| l.contains("set-wifi-enabled disabled")));
        assert!(log.iter().any(|l| l.contains("screen_brightness 127")));

        // Comma separator
        ex.log.lock().unwrap().clear();
        let res2 = engine.try_execute("WhatsApp'ı aç, sesi kıs", "", &ex, &NoopCallback);
        assert!(matches!(res2, SkillOutcome::Handled(_)));
        assert_eq!(
            ex.log.lock().unwrap().as_slice(),
            &["open_app:com.whatsapp", "press_key:25"]
        );

        // Risky conditional word must not be split
        assert_eq!(
            split_compound_clauses("Wi-Fi açıksa kapat ama değilse bırak").len(),
            1
        );

        // Non-skill first clause ("Tom ve Jerry indir") must not break PlayStoreSkill
        ex.log.lock().unwrap().clear();
        let ex_store = TestExecutor {
            xml: Mutex::new(
                r#"<hierarchy><node class="android.widget.Button" text="Yükle" clickable="true" bounds="[100,400][500,520]" /></hierarchy>"#
                    .to_string(),
            ),
            ..Default::default()
        };
        let res_tj = engine.try_execute("Tom ve Jerry indir", "", &ex_store, &NoopCallback);
        assert!(matches!(res_tj, SkillOutcome::Handled(_)));
        assert!(ex_store.log.lock().unwrap()[0].contains("tom%20ve%20jerry"));
    }

    #[test]
    fn wait_until_ui_stable_stops_on_hint_stability_and_cancel() {
        let cancel = CancelHandle::new();

        // Hint match on first read -> returns immediately after 1 poll
        let ex_hint = TestExecutor {
            xml_seq: Mutex::new(vec![
                r#"<hierarchy><node class="android.widget.Button" text="Yükle" clickable="true" bounds="[0,0][200,100]" /></hierarchy>"#.to_string(),
            ]),
            ..Default::default()
        };
        let r1 = wait_until_ui_stable_with_interval(&ex_hint, &cancel, 500, 10, &["Yükle"]);
        assert!(r1.matched_hint);
        assert_eq!(r1.polls, 1);

        // Stability on 2 consecutive identical frames after initial splash
        let frame_same = r#"<hierarchy><node class="android.widget.Button" text="Hazır" clickable="true" bounds="[0,0][200,100]" /></hierarchy>"#.to_string();
        let ex_stable = TestExecutor {
            xml_seq: Mutex::new(vec![
                r#"<hierarchy><node class="android.widget.TextView" text="Yükleniyor" bounds="[0,0][200,100]" /></hierarchy>"#.to_string(),
                frame_same.clone(),
                frame_same,
            ]),
            ..Default::default()
        };
        let r2 = wait_until_ui_stable_with_interval(&ex_stable, &cancel, 500, 5, &["Bulunmayan"]);
        assert!(r2.stabilized);
        assert_eq!(r2.polls, 3);

        // Cancellation returns immediately
        let cancelled = CancelHandle::new();
        cancelled.cancel();
        let ex_cancel = TestExecutor::default();
        let r3 = wait_until_ui_stable_with_interval(&ex_cancel, &cancelled, 500, 10, &[]);
        assert!(r3.cancelled);
        assert_eq!(r3.polls, 0);
    }

    #[test]
    fn system_control_handles_toggles_volume_brightness_nav_scroll_screenshot() {
        let engine = fast_engine();
        let ex = TestExecutor::default();

        assert!(matches!(engine.try_execute("Wi-Fi aç", "", &ex, &NoopCallback), SkillOutcome::Handled(_)));
        assert!(matches!(engine.try_execute("Bluetooth'u kapat", "", &ex, &NoopCallback), SkillOutcome::Handled(_)));
        assert!(matches!(engine.try_execute("Uçak modunu aç", "", &ex, &NoopCallback), SkillOutcome::Handled(_)));
        assert!(matches!(engine.try_execute("El fenerini aç", "", &ex, &NoopCallback), SkillOutcome::Handled(_)));
        assert!(matches!(engine.try_execute("Sesi kıs", "", &ex, &NoopCallback), SkillOutcome::Handled(_)));
        assert!(matches!(engine.try_execute("Sustur", "", &ex, &NoopCallback), SkillOutcome::Handled(_)));
        assert!(matches!(engine.try_execute("Parlaklığı %80 yap", "", &ex, &NoopCallback), SkillOutcome::Handled(_)));
        assert!(matches!(engine.try_execute("Geri git", "", &ex, &NoopCallback), SkillOutcome::Handled(_)));
        assert!(matches!(engine.try_execute("Ana ekrana dön", "", &ex, &NoopCallback), SkillOutcome::Handled(_)));
        assert!(matches!(engine.try_execute("Son uygulamalar", "", &ex, &NoopCallback), SkillOutcome::Handled(_)));
        assert!(matches!(engine.try_execute("Aşağı kaydır", "", &ex, &NoopCallback), SkillOutcome::Handled(_)));
        assert!(matches!(engine.try_execute("Yukarı kaydır", "", &ex, &NoopCallback), SkillOutcome::Handled(_)));
        assert!(matches!(engine.try_execute("Ekran görüntüsü al", "", &ex, &NoopCallback), SkillOutcome::Handled(_)));

        let log = ex.log.lock().unwrap().clone();
        assert!(log.iter().any(|l| l.contains("cmd wifi set-wifi-enabled enabled")));
        assert!(log.iter().any(|l| l.contains("cmd bluetooth_manager disable")));
        assert!(log.iter().any(|l| l.contains("cmd connectivity airplane-mode enable")));
        assert!(log.iter().any(|l| l.contains("cmd statusbar click-tile flashlight")));
        assert!(log.iter().any(|l| l == "press_key:25"));
        assert!(log.iter().any(|l| l.contains("screen_brightness 204")));
        assert!(log.iter().any(|l| l == "press_key:4"));
        assert!(log.iter().any(|l| l == "press_key:3"));
        assert!(log.iter().any(|l| l == "press_key:187"));
        assert!(log.iter().any(|l| l == "swipe:500,1300,500,450,300"));
        assert!(log.iter().any(|l| l == "swipe:500,450,500,1300,300"));
        assert!(log.iter().any(|l| l == "press_key:120"));
    }

    #[test]
    fn play_store_auto_taps_install_or_hands_off_on_multiple_results() {
        let engine = fast_engine();

        // Case 1: Known app -> opens market://details?id=... and auto-clicks Yükle (0 tokens!)
        let ex = TestExecutor {
            xml: Mutex::new(
                r#"<hierarchy><node class="android.widget.Button" text="Yükle" clickable="true" bounds="[100,400][500,520]" /></hierarchy>"#
                    .to_string(),
            ),
            ..Default::default()
        };
        let out = engine.try_execute("Spotify indir", "", &ex, &NoopCallback);
        assert!(matches!(out, SkillOutcome::Handled(_)));
        let log = ex.log.lock().unwrap().clone();
        assert!(log[0].contains("market://details?id=com.spotify.music"));
        assert!(log.contains(&"tap:300,460".to_string()));

        // Case 2: Unknown query with multiple Install buttons -> PassToLlm with concise hint!
        let ex_multi = TestExecutor {
            xml: Mutex::new(
                r#"<hierarchy>
                    <node class="android.widget.Button" text="Yükle" clickable="true" bounds="[100,200][300,300]" />
                    <node class="android.widget.Button" text="Yükle" clickable="true" bounds="[100,500][300,600]" />
                </hierarchy>"#
                    .to_string(),
            ),
            ..Default::default()
        };
        let out_multi = engine.try_execute("Bulmaca oyunu indir", "", &ex_multi, &NoopCallback);
        match out_multi {
            SkillOutcome::PassToLlm(Some(hint)) => {
                assert!(hint.contains("Play Store"));
                assert!(hint.contains("finish"));
            }
            other => panic!("expected PassToLlm(Some), got {other:?}"),
        }
        assert!(ex_multi.log.lock().unwrap()[0].contains("market://search?q=bulmaca%20oyunu"));

        // Case 3: Search-only in Play Store -> 0-token Handled without dumping XML
        let ex_search = TestExecutor::default();
        let out_search = engine.try_execute("Play Store'da satranç ara", "", &ex_search, &NoopCallback);
        assert!(matches!(out_search, SkillOutcome::Handled(_)));
        assert_eq!(ex_search.log.lock().unwrap().len(), 1);
    }

    #[test]
    fn direct_tap_and_type_with_turkish_case_insensitivity() {
        let engine = fast_engine();
        let ex = TestExecutor {
            xml: Mutex::new(
                r#"<hierarchy>
                    <node class="android.widget.Button" text="İleri" clickable="true" bounds="[200,800][600,900]" />
                    <node class="android.widget.EditText" text="" clickable="true" focused="true" bounds="[100,200][800,300]" />
                </hierarchy>"#
                    .to_string(),
            ),
            ..Default::default()
        };

        // Turkish 'İ' matches lowercase 'ileri' with dative suffix "'ye"
        let out = engine.try_execute("ileri'ye tıkla", "", &ex, &NoopCallback);
        assert!(matches!(out, SkillOutcome::Handled(_)));
        assert!(ex.log.lock().unwrap().contains(&"tap:400,850".to_string()));

        // Direct type into focused EditText preserving original case & Turkish chars
        ex.log.lock().unwrap().clear();
        let out_type = engine.try_execute("İstanbul hava durumu yaz", "", &ex, &NoopCallback);
        assert!(matches!(out_type, SkillOutcome::Handled(_)));
        assert!(ex.log.lock().unwrap().contains(&"type_text:İstanbul hava durumu".to_string()));

        // Recipient messaging phrase should NOT be swallowed by DirectTapSkill
        let out_msg = engine.try_execute("Ali'ye merhaba yaz", "", &ex, &NoopCallback);
        assert!(matches!(out_msg, SkillOutcome::PassToLlm(None)));
    }

    #[test]
    fn custom_skill_can_be_registered_cleanly() {
        struct ChessStubSkill;
        impl Skill for ChessStubSkill {
            fn name(&self) -> &'static str {
                "chess_stub"
            }
            fn can_handle(&self, command: &str, foreground: &str) -> bool {
                foreground.contains("com.chess") && command.contains("hamle")
            }
            fn execute(
                &self,
                _command: &str,
                _executor: &dyn DeviceExecutor,
                _callback: &dyn StatusCallback,
            ) -> SkillOutcome {
                SkillOutcome::Handled("e2-e4 oynandı.".to_string())
            }
        }

        let mut engine = fast_engine();
        engine.register_front(Box::new(ChessStubSkill));
        assert_eq!(engine.skill_names()[0], "chess_stub");

        let ex = TestExecutor::default();
        let res = engine.try_execute("en iyi hamleyi oyna", "com.chess/.MainActivity", &ex, &NoopCallback);
        assert_eq!(res, SkillOutcome::Handled("e2-e4 oynandı.".to_string()));
    }
}
