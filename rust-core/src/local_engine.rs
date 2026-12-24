use crate::bridge::{DeviceExecutor, StatusCallback};
use crate::skills::app_control::AppControlSkill;
use crate::skills::direct_tap::DirectTapSkill;
use crate::skills::play_store::PlayStoreSkill;
use crate::skills::system_control::SystemControlSkill;
use crate::skills::{Skill, SkillOutcome};

/// Runs registered 0-token local skills before any LLM API call.
/// To add a new skill (e.g. a chess helper or custom app skill), implement `Skill`
/// in `src/skills/<name>.rs` and register it in `default_registry()` or via `register()`.
pub struct LocalDecisionEngine {
    skills: Vec<Box<dyn Skill>>,
}

impl LocalDecisionEngine {
    /// Creates an empty engine (useful for isolated LLM-loop unit tests or custom registries).
    pub fn empty() -> Self {
        Self { skills: Vec::new() }
    }

    /// Creates the default production skill registry ordered by specificity:
    /// 1. `PlayStoreSkill` (download/install/Play Store search)
    /// 2. `SystemControlSkill` (Wi-Fi/BT/torch/airplane/volume/brightness/nav/scroll/screenshot)
    /// 3. `AppControlSkill` (open/close apps)
    /// 4. `DirectTapSkill` (single-step screen tap/type)
    pub fn default_registry() -> Self {
        let mut engine = Self::empty();
        engine.register(Box::new(PlayStoreSkill::new()));
        engine.register(Box::new(SystemControlSkill));
        engine.register(Box::new(AppControlSkill));
        engine.register(Box::new(DirectTapSkill));
        engine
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

    /// Evaluates skills in registration order. Returns `SkillOutcome::Handled` on the first
    /// skill that completes the request locally (0 LLM tokens), or `SkillOutcome::PassToLlm`
    /// carrying the most specific optional hint for the LLM.
    pub fn try_execute(
        &self,
        command: &str,
        foreground: &str,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        let mut last_hint: Option<String> = None;

        for skill in &self.skills {
            if skill.can_handle(command, foreground) {
                match skill.execute(command, executor, callback) {
                    SkillOutcome::Handled(summary) => return SkillOutcome::Handled(summary),
                    SkillOutcome::PassToLlm(hint) => {
                        if hint.is_some() {
                            last_hint = hint;
                        }
                        // A matching skill already performed side effects (e.g. opened Play Store)
                        // or explicitly decided LLM disambiguation is required -> stop chaining.
                        return SkillOutcome::PassToLlm(last_hint);
                    }
                }
            }
        }

        SkillOutcome::PassToLlm(last_hint)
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
    use std::sync::Mutex;
    use std::time::Duration;

    #[derive(Default)]
    struct TestExecutor {
        log: Mutex<Vec<String>>,
        xml: Mutex<String>,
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
        let mut engine = LocalDecisionEngine::empty();
        engine.register(Box::new(PlayStoreSkill::with_wait(Duration::ZERO)));
        engine.register(Box::new(SystemControlSkill));
        engine.register(Box::new(AppControlSkill));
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

        // Compound command must pass through to LLM!
        ex.log.lock().unwrap().clear();
        let res = engine.try_execute("YouTube'u aç ve kedi videosu ara", "", &ex, &NoopCallback);
        assert!(matches!(res, SkillOutcome::PassToLlm(None)));
        assert!(ex.log.lock().unwrap().is_empty());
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
