use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

use crate::bridge::{DeviceExecutor, StatusCallback};
use crate::skills::universal_intent::MediaAction;
use crate::skills::{
    is_valid_package_name, normalize_tr, shell_single_quote, Skill, SkillOutcome,
};

pub const ROUTINES_SCHEMA_VERSION: u32 = 1;
pub const MAX_ROUTINE_SLEEP_MS: u32 = 5_000;
pub const MAX_ROUTINE_STEPS: usize = 20;

/// On-disk JSON schema (`<filesDir>/routines.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoutinesFile {
    pub schema_version: u32,
    pub routines: Vec<Routine>,
}

impl Default for RoutinesFile {
    fn default() -> Self {
        Self {
            schema_version: ROUTINES_SCHEMA_VERSION,
            routines: Vec::new(),
        }
    }
}

/// User- or community-defined routine (no APK recompile required).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Routine {
    pub id: String,
    /// Turkish/English trigger phrases (case/diacritic insensitive).
    pub triggers: Vec<String>,
    /// Optional human-readable description.
    #[serde(default)]
    pub description: Option<String>,
    /// Strictly typed allowlisted steps (NO arbitrary shell command strings!).
    pub steps: Vec<RoutineStep>,
}

/// Whitelisted safe step variants.
/// Using `#[serde(tag = "type", rename_all = "snake_case")]` and `deny_unknown_fields`
/// prevents smuggling arbitrary shell strings via JSON.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RoutineStep {
    /// Sets screen brightness percentage (`0..=100`).
    SetBrightness { percent: u8 },
    /// Enables/disables Do Not Disturb (`cmd notification set_dnd on|off`).
    SetDnd { enabled: bool },
    /// Sets media or ring stream volume (`0..=100` mapped safely to index).
    SetVolume { stream: VolumeStream, percent: u8 },
    /// Toggles Wi-Fi via `svc wifi enable|disable`.
    SetWifi { enabled: bool },
    /// Toggles Bluetooth via `svc bluetooth enable|disable`.
    SetBluetooth { enabled: bool },
    /// Launches an app by validated Android package name.
    OpenApp { package: String },
    /// Opens an allowlisted URL (`https://`, `http://`, or `geo:`).
    OpenUrl { url: String },
    /// Dispatches a media control keyevent (`play_pause` | `next` | `previous`).
    MediaKey { key: RoutineMediaKey },
    /// Sleeps between steps (capped at `MAX_ROUTINE_SLEEP_MS`).
    SleepMs { ms: u32 },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VolumeStream {
    Media,
    Ring,
    Alarm,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RoutineMediaKey {
    PlayPause,
    Next,
    Previous,
}

impl From<RoutineMediaKey> for MediaAction {
    fn from(k: RoutineMediaKey) -> Self {
        match k {
            RoutineMediaKey::PlayPause => MediaAction::PlayPause,
            RoutineMediaKey::Next => MediaAction::Next,
            RoutineMediaKey::Previous => MediaAction::Previous,
        }
    }
}

/// Validation errors returned when loading or compiling untrusted `routines.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoutineValidationError {
    EmptyId,
    EmptyTriggers,
    TooManySteps(usize),
    BrightnessOutOfRange(u8),
    VolumeOutOfRange(u8),
    InvalidPackageName(String),
    ForbiddenUrlScheme(String),
    ControlCharInUrl,
    SleepTooLong(u32),
}

impl std::fmt::Display for RoutineValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

/// Validates a routine against the safety allowlist before execution.
pub fn validate_routine(routine: &Routine) -> Result<(), RoutineValidationError> {
    if routine.id.trim().is_empty() {
        return Err(RoutineValidationError::EmptyId);
    }
    if routine.triggers.is_empty()
        || routine.triggers.iter().all(|t| t.trim().is_empty())
    {
        return Err(RoutineValidationError::EmptyTriggers);
    }
    if routine.steps.len() > MAX_ROUTINE_STEPS {
        return Err(RoutineValidationError::TooManySteps(routine.steps.len()));
    }

    for step in &routine.steps {
        match step {
            RoutineStep::SetBrightness { percent } if *percent > 100 => {
                return Err(RoutineValidationError::BrightnessOutOfRange(*percent));
            }
            RoutineStep::SetVolume { percent, .. } if *percent > 100 => {
                return Err(RoutineValidationError::VolumeOutOfRange(*percent));
            }
            RoutineStep::OpenApp { package } if !is_valid_package_name(package) => {
                return Err(RoutineValidationError::InvalidPackageName(package.clone()));
            }
            RoutineStep::OpenUrl { url } => {
                if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
                    return Err(RoutineValidationError::ControlCharInUrl);
                }
                let lower = url.to_ascii_lowercase();
                if !(lower.starts_with("https://")
                    || lower.starts_with("http://")
                    || lower.starts_with("geo:"))
                {
                    return Err(RoutineValidationError::ForbiddenUrlScheme(url.clone()));
                }
            }
            RoutineStep::SleepMs { ms } if *ms > MAX_ROUTINE_SLEEP_MS => {
                return Err(RoutineValidationError::SleepTooLong(*ms));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Compiles a validated `RoutineStep` into a single safe Shizuku shell command.
pub fn compile_step_to_shell(step: &RoutineStep) -> String {
    match step {
        RoutineStep::SetBrightness { percent } => {
            // Android system brightness scale: 0..=255
            let val = ((*percent as u32) * 255) / 100;
            format!("settings put system screen_brightness {val}")
        }
        RoutineStep::SetDnd { enabled } => {
            let mode = if *enabled { "on" } else { "off" };
            format!("cmd notification set_dnd {mode}")
        }
        RoutineStep::SetVolume { stream, percent } => {
            let stream_idx = match stream {
                VolumeStream::Media => 3, // STREAM_MUSIC
                VolumeStream::Ring => 2,  // STREAM_RING
                VolumeStream::Alarm => 4, // STREAM_ALARM
            };
            // Typical Android music scale is 0..=15; clamp percentage safely.
            let max_steps = match stream {
                VolumeStream::Media => 15,
                VolumeStream::Ring | VolumeStream::Alarm => 7,
            };
            let idx = ((*percent as u32) * max_steps) / 100;
            format!("media volume --stream {stream_idx} --set {idx}")
        }
        RoutineStep::SetWifi { enabled } => {
            format!("svc wifi {}", if *enabled { "enable" } else { "disable" })
        }
        RoutineStep::SetBluetooth { enabled } => {
            format!(
                "svc bluetooth {}",
                if *enabled { "enable" } else { "disable" }
            )
        }
        RoutineStep::OpenApp { package } => {
            format!("monkey -p {package} -c android.intent.category.LAUNCHER 1")
        }
        RoutineStep::OpenUrl { url } => {
            format!(
                "am start -a android.intent.action.VIEW -d {}",
                shell_single_quote(url)
            )
        }
        RoutineStep::MediaKey { key } => {
            let action: MediaAction = (*key).into();
            format!("cmd media_session dispatch {}", action.media_session_cmd())
        }
        RoutineStep::SleepMs { ms } => {
            let secs = (*ms as f32) / 1000.0;
            format!("sleep {secs:.2}")
        }
    }
}

/// Layer 3: User-Editable JSON Routines skill.
#[derive(Default)]
pub struct RoutinesSkill {
    routines: Vec<Routine>,
}

impl RoutinesSkill {
    pub fn from_routines(routines: Vec<Routine>) -> Result<Self, RoutineValidationError> {
        for r in &routines {
            validate_routine(r)?;
        }
        Ok(Self { routines })
    }

    pub fn from_data_dir(data_dir: Option<&str>) -> Self {
        let Some(dir) = data_dir.map(str::trim).filter(|s| !s.is_empty()) else {
            return Self::default();
        };
        let path = Path::new(dir).join("routines.json");
        Self::load_from_path(&path).unwrap_or_default()
    }

    pub fn load_from_path(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            return Ok(Self {
                routines: Vec::new(),
            });
        }
        let raw = fs::read_to_string(path).map_err(|e| format!("read routines.json: {e}"))?;
        let parsed: RoutinesFile =
            serde_json::from_str(&raw).map_err(|e| format!("parse routines.json: {e}"))?;
        Self::from_routines(parsed.routines).map_err(|e| format!("invalid routine: {e}"))
    }

    pub fn find_matching_routine(&self, prompt: &str) -> Option<&Routine> {
        let norm_prompt = normalize_tr(prompt.trim());
        self.routines.iter().find(|r| {
            r.triggers.iter().any(|trig| {
                let norm_trig = normalize_tr(trig.trim());
                !norm_trig.is_empty()
                    && (norm_prompt == norm_trig
                        || norm_prompt == format!("{norm_trig} ac")
                        || norm_prompt == format!("{norm_trig} baslat")
                        || norm_prompt == format!("start {norm_trig}"))
            })
        })
    }
}

impl Skill for RoutinesSkill {
    fn name(&self) -> &'static str {
        "routines"
    }

    fn can_handle(&self, command: &str, _foreground: &str) -> bool {
        self.find_matching_routine(command).is_some()
    }

    fn execute(
        &self,
        command: &str,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        let Some(routine) = self.find_matching_routine(command) else {
            return SkillOutcome::PassToLlm(None);
        };

        if validate_routine(routine).is_err() {
            return SkillOutcome::PassToLlm(None);
        }

        callback.on_status(0, "skill", &format!("Rutin çalıştırılıyor: {}", routine.id));
        for (idx, step) in routine.steps.iter().enumerate() {
            let cmd = compile_step_to_shell(step);
            if let Err(err) = executor.run_shell(&cmd) {
                return SkillOutcome::PassToLlm(Some(format!(
                    "İpucu: '{}' rutininin {}/{} adımı başarısız oldu ({err}).",
                    routine.id,
                    idx + 1,
                    routine.steps.len()
                )));
            }
        }

        SkillOutcome::Handled(format!(
            "Rutin çalıştırıldı: {} ({} adım)",
            routine.id,
            routine.steps.len()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MockExec {
        cmds: Mutex<Vec<String>>,
    }
    impl DeviceExecutor for MockExec {
        fn get_foreground_app(&self) -> Result<String, String> { Ok(String::new()) }
        fn dump_ui_xml(&self) -> Result<String, String> { Ok(String::new()) }
        fn take_screenshot_png(&self) -> Result<Vec<u8>, String> { Ok(vec![]) }
        fn tap(&self, _x: i32, _y: i32) -> Result<String, String> { Ok("ok".into()) }
        fn long_press(&self, _x: i32, _y: i32, _ms: u32) -> Result<String, String> { Ok("ok".into()) }
        fn swipe(&self, _x1: i32, _y1: i32, _x2: i32, _y2: i32, _ms: u32) -> Result<String, String> { Ok("ok".into()) }
        fn type_text(&self, _text: &str) -> Result<String, String> { Ok("ok".into()) }
        fn press_key(&self, _keycode: i32) -> Result<String, String> { Ok("ok".into()) }
        fn open_app(&self, _p: &str) -> Result<String, String> { Ok("ok".into()) }
        fn run_shell(&self, cmd: &str) -> Result<String, String> {
            self.cmds.lock().unwrap().push(cmd.to_string());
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
    fn executes_valid_routine_and_rejects_raw_shell() {
        let json = r#"{
            "schema_version": 1,
            "routines": [{
                "id": "uyku_modu",
                "triggers": ["uyku modu", "iyi geceler"],
                "steps": [
                    { "type": "set_wifi", "enabled": false },
                    { "type": "set_brightness", "percent": 10 },
                    { "type": "media_key", "key": "play_pause" }
                ]
            }]
        }"#;
        let parsed: RoutinesFile = serde_json::from_str(json).unwrap();
        let skill = RoutinesSkill::from_routines(parsed.routines).unwrap();
        let ex = MockExec::default();
        assert!(skill.can_handle("İyi geceler", ""));
        match skill.execute("İyi geceler", &ex, &NoopCb) {
            SkillOutcome::Handled(s) => assert!(s.contains("uyku_modu")),
            other => panic!("expected Handled, got {other:?}"),
        }
        assert_eq!(ex.cmds.lock().unwrap().len(), 3);

        // Unknown raw_shell step must be rejected by deny_unknown_fields
        let bad = r#"{"type": "run_shell", "cmd": "rm -rf /"}"#;
        assert!(serde_json::from_str::<RoutineStep>(bad).is_err());
    }
}
