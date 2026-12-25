use std::time::Duration;

use crate::bridge::{CancelHandle, DeviceExecutor, StatusCallback};
use crate::skills::{
    is_compound_command, normalize_command, percent_encode_query, resolve_known_package,
    shell_escape_single_quoted, strip_turkish_accusative_for_app, turkish_ascii_fold,
    turkish_lower, wait_until_ui_stable_with_interval, Skill, SkillContext, SkillOutcome,
    UI_STABLE_MAX_WAIT_MS, UI_STABLE_POLL_INTERVAL_MS,
};

#[derive(Debug, Clone, PartialEq, Eq)]
struct PlayStoreIntent {
    query: String,
    search_only: bool,
}

fn strip_store_prefixes(s: &str) -> String {
    let mut cur = s.trim().to_string();
    const STORE_PREFIXES: &[&str] = &[
        "google play store'da ",
        "google play store'dan ",
        "google play storeda ",
        "google play storedan ",
        "google play'de ",
        "google play'den ",
        "google playde ",
        "google playden ",
        "play store'da ",
        "play store'dan ",
        "play storeda ",
        "play storedan ",
        "play store ",
        "google play ",
    ];
    for p in STORE_PREFIXES {
        if let Some(rest) = cur.strip_prefix(p) {
            cur = rest.trim().to_string();
            break;
        }
    }
    cur
}

fn is_play_store_compound(norm: &str) -> bool {
    if !is_compound_command(norm) {
        return false;
    }
    let padded = format!(" {norm} ");
    const HARD_CONNECTORS: &[&str] = &[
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
    if HARD_CONNECTORS.iter().any(|c| padded.contains(c)) || norm.contains(',') {
        return true;
    }
    if let Some((before_ve, _after_ve)) = padded.split_once(" ve ") {
        let before_fold = turkish_ascii_fold(before_ve.trim());
        const ACTION_ENDINGS: &[&str] = &[
            "ac", "kapat", "durdur", "baslat", "tikla", "bas", "dokun", "sec", "git", "don",
            "kaydir", "kis", "sustur", "artir", "arttir", "yukselt", "indir", "yukle", "kur",
            "yaz", "ara", "arat", "al", "cek", "open", "close", "tap", "click", "press", "type",
            "search", "download", "install",
        ];
        let last_word = before_fold.split_whitespace().last().unwrap_or("");
        if ACTION_ENDINGS.contains(&last_word) {
            return true;
        }
        return false;
    }
    true
}

fn parse_play_store_intent(command: &str) -> Option<PlayStoreIntent> {
    let norm = normalize_command(command);
    if norm.is_empty() || is_play_store_compound(&norm) {
        return None;
    }

    let base = norm
        .strip_suffix(" lütfen")
        .or_else(|| norm.strip_suffix(" lutfen"))
        .unwrap_or(&norm)
        .trim();

    let mentions_store = base.contains("play store") || base.contains("google play");

    // Search-only explicitly targeting Play Store
    if mentions_store {
        for verb in [" ara", " arat", " bul", " search"] {
            if let Some(head) = base.strip_suffix(verb) {
                let query = strip_turkish_accusative_for_app(&strip_store_prefixes(head));
                if !query.is_empty() {
                    return Some(PlayStoreIntent {
                        query,
                        search_only: true,
                    });
                }
            }
        }
    }

    // Install / Download patterns (Turkish & English)
    const INSTALL_VERBS: &[&str] = &[
        " indirir misin",
        " indirebilir misin",
        " indirsene",
        " indir",
        " yükler misin",
        " yukler misin",
        " yüklesene",
        " yuklesene",
        " yükle",
        " yukle",
        " kurar mısın",
        " kur",
    ];
    for verb in INSTALL_VERBS {
        if let Some(head) = base.strip_suffix(verb) {
            let cleaned = strip_turkish_accusative_for_app(&strip_store_prefixes(head));
            let folded = turkish_ascii_fold(&cleaned);
            // Avoid intercepting generic non-app downloads like "bu fotoğrafı indir"
            if cleaned.is_empty()
                || matches!(
                    folded.as_str(),
                    "dosya" | "dosyayi" | "resim" | "resmi" | "fotograf" | "fotografi" | "video" | "videoyu" | "pdf" | "bu" | "bunu"
                )
            {
                return None;
            }
            return Some(PlayStoreIntent {
                query: cleaned,
                search_only: false,
            });
        }
    }

    for prefix in ["install ", "download "] {
        if let Some(tail) = base.strip_prefix(prefix) {
            let cleaned = strip_turkish_accusative_for_app(&strip_store_prefixes(tail));
            if !cleaned.is_empty() {
                return Some(PlayStoreIntent {
                    query: cleaned,
                    search_only: false,
                });
            }
        }
    }

    None
}

fn is_install_button_label(label: &str) -> bool {
    let low = turkish_lower(label.trim());
    matches!(low.as_str(), "yükle" | "yukle" | "install" | "ücretsiz yükle")
}

fn is_already_installed_markers(labels: &[String]) -> bool {
    let has_uninstall = labels
        .iter()
        .any(|l| matches!(l.as_str(), "kaldır" | "kaldir" | "uninstall"));
    let has_open = labels.iter().any(|l| matches!(l.as_str(), "aç" | "ac" | "open" | "oyna" | "play"));
    let has_update = labels
        .iter()
        .any(|l| matches!(l.as_str(), "güncelle" | "guncelle" | "update"));
    has_uninstall && has_open && !has_update
}

pub struct PlayStoreSkill {
    max_wait_ms: u64,
    poll_interval_ms: u64,
}

impl PlayStoreSkill {
    pub fn new() -> Self {
        Self {
            max_wait_ms: UI_STABLE_MAX_WAIT_MS,
            poll_interval_ms: UI_STABLE_POLL_INTERVAL_MS,
        }
    }

    pub fn with_wait(wait_duration: Duration) -> Self {
        let ms = (wait_duration.as_millis() as u64).min(UI_STABLE_MAX_WAIT_MS);
        Self {
            max_wait_ms: ms,
            poll_interval_ms: if ms == 0 {
                0
            } else {
                UI_STABLE_POLL_INTERVAL_MS.min(ms)
            },
        }
    }

    fn execute_inner(
        &self,
        command: &str,
        cancel: &CancelHandle,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        let Some(intent) = parse_play_store_intent(command) else {
            return SkillOutcome::PassToLlm(None);
        };

        let known_pkg = if !intent.search_only {
            resolve_known_package(&intent.query)
        } else {
            None
        };

        let uri = if let Some(pkg) = known_pkg {
            format!("market://details?id={pkg}")
        } else {
            format!("market://search?q={}&c=apps", percent_encode_query(&intent.query))
        };

        callback.on_status(0, "skill", &format!("Play Store açılıyor: {}", intent.query));
        let escaped_uri = shell_escape_single_quoted(&uri);
        let am_cmd = format!("am start -a android.intent.action.VIEW -d {escaped_uri}");
        if let Err(e) = executor.run_shell(&am_cmd) {
            return SkillOutcome::PassToLlm(Some(format!("Play Store intent hatası ({e}).")));
        }

        if intent.search_only {
            return SkillOutcome::Handled(format!(
                "Play Store'da '{}' araması açıldı.",
                intent.query
            ));
        }

        callback.on_status(0, "skill", "Yükle butonu bekleniyor...");
        let stable = wait_until_ui_stable_with_interval(
            executor,
            cancel,
            self.max_wait_ms,
            self.poll_interval_ms,
            &["Yükle", "Install", "Ücretsiz yükle", "Kaldır", "Uninstall"],
        );
        if stable.cancelled {
            return SkillOutcome::PassToLlm(None);
        }

        let Some(pruned) = stable.pruned else {
            return SkillOutcome::PassToLlm(Some(format!(
                "Play Store '{}' için açıldı; get_ui_tree ile Yükle/Install butonunu bulup tıkla.",
                intent.query
            )));
        };

        let install_buttons: Vec<_> = pruned
            .elements
            .iter()
            .filter(|el| el.is_interactive() && is_install_button_label(&el.label))
            .collect();

        if install_buttons.len() == 1 || (known_pkg.is_some() && !install_buttons.is_empty()) {
            let btn = install_buttons[0];
            let (x, y) = btn.center;
            callback.on_status(0, "skill", &format!("Tıklanıyor: {}", btn.label));
            return match executor.tap(x, y) {
                Ok(_) => SkillOutcome::Handled(format!(
                    "'{}' için Play Store'da {} butonuna tıklandı.",
                    intent.query, btn.label
                )),
                Err(e) => SkillOutcome::PassToLlm(Some(format!("Yükle tıklama hatası ({e})."))),
            };
        }

        if known_pkg.is_some() && install_buttons.is_empty() {
            let lower_labels: Vec<String> = pruned
                .elements
                .iter()
                .map(|e| turkish_lower(&e.label))
                .collect();
            if is_already_installed_markers(&lower_labels) {
                return SkillOutcome::Handled(format!("'{}' zaten cihazda yüklü.", intent.query));
            }
        }

        SkillOutcome::PassToLlm(Some(format!(
            "Play Store '{}' için açıldı ({} Yükle butonu bulundu). Doğru uygulamayı seçip Yükle/Install butonuna basmadan finish çağırma.",
            intent.query,
            install_buttons.len()
        )))
    }
}

impl Default for PlayStoreSkill {
    fn default() -> Self {
        Self::new()
    }
}

impl Skill for PlayStoreSkill {
    fn name(&self) -> &'static str {
        "play_store"
    }

    fn can_handle(&self, command: &str, _foreground: &str) -> bool {
        parse_play_store_intent(command).is_some()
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
