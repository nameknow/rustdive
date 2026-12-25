use std::sync::Arc;

use crate::bridge::{DeviceExecutor, StatusCallback};
use crate::skills::{
    is_compound_command, normalize_command, resolve_app_package, shell_escape_single_quoted,
    strip_turkish_accusative_for_app, turkish_ascii_fold, Skill, SkillContext, SkillOutcome,
};

#[derive(Debug, Clone, PartialEq, Eq)]
enum AppIntent {
    Open(String),
    Close(String),
    CloseForeground,
}

const SYSTEM_TOGGLE_WORDS: &[&str] = &[
    "wifi",
    "wi-fi",
    "kablosuz",
    "bluetooth",
    "fener",
    "el feneri",
    "flas",
    "flashlight",
    "torch",
    "ucak modu",
    "ucak modunu",
    "airplane",
    "ses",
    "sesi",
    "parlaklik",
    "parlakligi",
    "otomatik parlaklik",
    "ekran goruntusu",
    "ekran",
];

fn parse_intent(command: &str) -> Option<AppIntent> {
    let norm = normalize_command(command);
    if norm.is_empty() || is_compound_command(&norm) {
        return None;
    }

    // Polite endings stripped first.
    let base = norm
        .strip_suffix(" lütfen")
        .or_else(|| norm.strip_suffix(" lutfen"))
        .unwrap_or(&norm)
        .trim();

    // Open patterns (Turkish suffix verbs & English prefix verbs)
    const TR_OPEN_VERBS: &[&str] = &[
        " açar mısın",
        " acar misin",
        " açabilir misin",
        " acabilir misin",
        " açsana",
        " acsana",
        " başlat",
        " baslat",
        " aç",
        " ac",
        " gir",
    ];
    for verb in TR_OPEN_VERBS {
        if let Some(head) = base.strip_suffix(verb) {
            let target = head.trim();
            if target.is_empty() || is_system_toggle_target(target) {
                return None;
            }
            return Some(AppIntent::Open(target.to_string()));
        }
    }
    for prefix in ["open ", "launch ", "start "] {
        if let Some(tail) = base.strip_prefix(prefix) {
            let target = tail.trim();
            if target.is_empty() || is_system_toggle_target(target) {
                return None;
            }
            return Some(AppIntent::Open(target.to_string()));
        }
    }

    // Close / force-stop patterns
    const TR_CLOSE_VERBS: &[&str] = &[
        " zorla durdur",
        " kapatır mısın",
        " kapatir misin",
        " kapatabilir misin",
        " kapatsana",
        " kapat",
        " durdur",
    ];
    for verb in TR_CLOSE_VERBS {
        if let Some(head) = base.strip_suffix(verb) {
            let target = head.trim();
            if target.is_empty() || is_system_toggle_target(target) {
                return None;
            }
            let folded = turkish_ascii_fold(target);
            if matches!(
                folded.as_str(),
                "bu" | "bunu" | "uygulama" | "uygulamayi" | "aktif uygulamayi" | "bu uygulamayi"
            ) {
                return Some(AppIntent::CloseForeground);
            }
            return Some(AppIntent::Close(target.to_string()));
        }
    }
    for prefix in ["close ", "stop ", "force stop ", "kill "] {
        if let Some(tail) = base.strip_prefix(prefix) {
            let target = tail.trim();
            if target.is_empty() || is_system_toggle_target(target) {
                return None;
            }
            let folded = turkish_ascii_fold(target);
            if matches!(folded.as_str(), "app" | "this app" | "current app") {
                return Some(AppIntent::CloseForeground);
            }
            return Some(AppIntent::Close(target.to_string()));
        }
    }

    None
}

fn is_system_toggle_target(target: &str) -> bool {
    let folded = turkish_ascii_fold(target);
    SYSTEM_TOGGLE_WORDS
        .iter()
        .any(|&w| folded == w || folded.starts_with(&format!("{w} ")) || folded.ends_with(&format!(" {w}")))
}

fn looks_like_package(s: &str) -> bool {
    s.contains('.')
        && !s.contains(' ')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_')
}

pub struct AppControlSkill {
    installed_apps: Arc<Vec<(String, String)>>,
}

impl AppControlSkill {
    pub fn new() -> Self {
        Self {
            installed_apps: Arc::new(Vec::new()),
        }
    }

    pub fn with_installed_apps(installed_apps: Arc<Vec<(String, String)>>) -> Self {
        Self { installed_apps }
    }

    fn execute_inner(
        &self,
        command: &str,
        installed_apps: &[(String, String)],
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        let Some(intent) = parse_intent(command) else {
            return SkillOutcome::PassToLlm(None);
        };

        let apps_slice = if !installed_apps.is_empty() {
            installed_apps
        } else {
            self.installed_apps.as_slice()
        };

        match intent {
            AppIntent::Open(raw_target) => {
                let cleaned = strip_turkish_accusative_for_app(&raw_target);
                let target_arg = resolve_app_package(&cleaned, apps_slice)
                    .unwrap_or_else(|| cleaned.clone());

                callback.on_status(0, "skill", &format!("Açılıyor: {cleaned}"));
                match executor.open_app(&target_arg) {
                    Ok(_) => SkillOutcome::Handled(format!("{cleaned} açıldı.")),
                    Err(e) => SkillOutcome::PassToLlm(Some(format!(
                        "'{cleaned}' yerel olarak açılamadı ({e})."
                    ))),
                }
            }
            AppIntent::Close(raw_target) => {
                let cleaned = strip_turkish_accusative_for_app(&raw_target);
                let pkg = if let Some(resolved) = resolve_app_package(&cleaned, apps_slice) {
                    Some(resolved)
                } else if looks_like_package(&cleaned) {
                    Some(cleaned.clone())
                } else {
                    // Try locating package via `pm list packages`.
                    let token: String = turkish_ascii_fold(&cleaned)
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric())
                        .collect();
                    if token.len() >= 3 {
                        let escaped = shell_escape_single_quoted(&token);
                        let cmd = format!("pm list packages | grep -i {escaped} | head -n 2");
                        if let Ok(out) = executor.run_shell(&cmd) {
                            let pkgs: Vec<&str> = out
                                .lines()
                                .filter_map(|l| l.trim().strip_prefix("package:"))
                                .filter(|p| !p.is_empty())
                                .collect();
                            if pkgs.len() == 1 {
                                Some(pkgs[0].to_string())
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                };

                let Some(pkg_name) = pkg else {
                    return SkillOutcome::PassToLlm(Some(format!(
                        "'{cleaned}' için paket adı bulunamadı; pm list packages ile bulup am force-stop kullan."
                    )));
                };

                callback.on_status(0, "skill", &format!("Kapatılıyor: {cleaned}"));
                let escaped_pkg = shell_escape_single_quoted(&pkg_name);
                match executor.run_shell(&format!("am force-stop {escaped_pkg}")) {
                    Ok(_) => SkillOutcome::Handled(format!("{cleaned} kapatıldı ({pkg_name}).")),
                    Err(e) => SkillOutcome::PassToLlm(Some(format!(
                        "am force-stop başarısız ({e})."
                    ))),
                }
            }
            AppIntent::CloseForeground => {
                let fg = executor.get_foreground_app().unwrap_or_default();
                let pkg = fg.split('/').next().unwrap_or("").trim();
                if pkg.is_empty()
                    || pkg == "bilinmiyor"
                    || pkg == "com.rustdive.app"
                    || pkg.contains("launcher")
                    || pkg.contains("systemui")
                {
                    return SkillOutcome::PassToLlm(Some(
                        "Kapatılacak ön plan uygulaması belirlenemedi.".to_string(),
                    ));
                }
                callback.on_status(0, "skill", &format!("Kapatılıyor: {pkg}"));
                let escaped_pkg = shell_escape_single_quoted(pkg);
                match executor.run_shell(&format!("am force-stop {escaped_pkg}")) {
                    Ok(_) => SkillOutcome::Handled(format!("Aktif uygulama kapatıldı ({pkg}).")),
                    Err(e) => SkillOutcome::PassToLlm(Some(format!("am force-stop başarısız ({e})."))),
                }
            }
        }
    }
}

impl Default for AppControlSkill {
    fn default() -> Self {
        Self::new()
    }
}

impl Skill for AppControlSkill {
    fn name(&self) -> &'static str {
        "app_control"
    }

    fn can_handle(&self, command: &str, _foreground: &str) -> bool {
        parse_intent(command).is_some()
    }

    fn execute(
        &self,
        command: &str,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        self.execute_inner(command, self.installed_apps.as_slice(), executor, callback)
    }

    fn execute_with_context(
        &self,
        command: &str,
        ctx: &SkillContext<'_>,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        self.execute_inner(command, ctx.installed_apps, executor, callback)
    }
}
