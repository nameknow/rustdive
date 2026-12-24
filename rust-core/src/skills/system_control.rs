use crate::bridge::{DeviceExecutor, StatusCallback};
use crate::skills::{is_compound_command, normalize_command, turkish_ascii_fold, Skill, SkillOutcome};

#[derive(Debug, Clone, PartialEq, Eq)]
enum SystemAction {
    Wifi(bool),
    Bluetooth(bool),
    Flashlight(bool),
    AirplaneMode(bool),
    VolumeUp,
    VolumeDown,
    VolumeMute,
    VolumeMax,
    BrightnessPercent(u8),
    BrightnessDelta(i32),
    BrightnessAuto(bool),
    KeyBack,
    KeyHome,
    KeyRecents,
    ScrollDown,
    ScrollUp,
    Screenshot,
}

fn has_enable_word(f: &str) -> bool {
    f.ends_with(" ac")
        || f.ends_with(" acik")
        || f.ends_with(" etkinlestir")
        || f.ends_with(" aktif et")
        || f.ends_with(" on")
        || f.starts_with("enable ")
        || f.starts_with("turn on ")
}

fn has_disable_word(f: &str) -> bool {
    f.ends_with(" kapat")
        || f.ends_with(" kapali")
        || f.ends_with(" devre disi birak")
        || f.ends_with(" off")
        || f.starts_with("disable ")
        || f.starts_with("turn off ")
}

fn extract_first_number(f: &str) -> Option<u32> {
    let mut digits = String::new();
    for ch in f.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
        } else if !digits.is_empty() {
            break;
        }
    }
    if digits.is_empty() {
        None
    } else {
        digits.parse().ok()
    }
}

fn parse_system_action(command: &str) -> Option<SystemAction> {
    let norm = normalize_command(command);
    if norm.is_empty() || is_compound_command(&norm) {
        return None;
    }
    let f = turkish_ascii_fold(&norm);
    let f = f
        .strip_suffix(" lutfen")
        .or_else(|| f.strip_suffix(" misin"))
        .unwrap_or(&f)
        .trim();

    // Wi-Fi
    if f.contains("wi-fi") || f.contains("wifi") || f.contains("kablosuz ag") {
        if has_enable_word(f) {
            return Some(SystemAction::Wifi(true));
        }
        if has_disable_word(f) {
            return Some(SystemAction::Wifi(false));
        }
    }

    // Bluetooth
    if f.contains("bluetooth") {
        if has_enable_word(f) {
            return Some(SystemAction::Bluetooth(true));
        }
        if has_disable_word(f) {
            return Some(SystemAction::Bluetooth(false));
        }
    }

    // Flashlight / Torch
    if f.contains("fener") || f.contains("flashlight") || f.contains("torch") || f.contains("flas") {
        if has_enable_word(f) {
            return Some(SystemAction::Flashlight(true));
        }
        if has_disable_word(f) {
            return Some(SystemAction::Flashlight(false));
        }
    }

    // Airplane mode
    if f.contains("ucak modu") || f.contains("airplane") {
        if has_enable_word(f) {
            return Some(SystemAction::AirplaneMode(true));
        }
        if has_disable_word(f) {
            return Some(SystemAction::AirplaneMode(false));
        }
    }

    // Volume
    if matches!(
        f,
        "sustur" | "sessize al" | "sesi kapat" | "sesi sustur" | "mute" | "mute volume"
    ) {
        return Some(SystemAction::VolumeMute);
    }
    if f.contains("ses") || f.contains("volume") {
        if f.contains("fulle") || f.contains("maksimum") || f.contains("max") || f.contains("en yuksek") {
            return Some(SystemAction::VolumeMax);
        }
        if f.contains("kis") || f.contains("azalt") || f.contains("dusur") || f.contains("down") || f.contains("lower") {
            return Some(SystemAction::VolumeDown);
        }
        if f.contains("ac") || f.contains("artir") || f.contains("arttir") || f.contains("yukselt") || f.contains("up") || f.contains("raise") {
            return Some(SystemAction::VolumeUp);
        }
    }

    // Brightness
    if f.contains("parlaklik") || f.contains("parlaklig") || f.contains("brightness") {
        if f.contains("otomatik") || f.contains("auto") {
            if has_disable_word(f) {
                return Some(SystemAction::BrightnessAuto(false));
            }
            if has_enable_word(f) {
                return Some(SystemAction::BrightnessAuto(true));
            }
        }
        if let Some(num) = extract_first_number(f) {
            return Some(SystemAction::BrightnessPercent(num.min(100) as u8));
        }
        if f.contains("fulle") || f.contains("maksimum") || f.contains("max") || f.contains("tam") {
            return Some(SystemAction::BrightnessPercent(100));
        }
        if f.contains("minimum") || f.contains("min") || f.contains("en dusuk") {
            return Some(SystemAction::BrightnessPercent(10));
        }
        if f.contains("kis") || f.contains("azalt") || f.contains("dusur") || f.contains("down") || f.contains("lower") {
            return Some(SystemAction::BrightnessDelta(-60));
        }
        if f.contains("ac") || f.contains("artir") || f.contains("arttir") || f.contains("yukselt") || f.contains("up") || f.contains("raise") {
            return Some(SystemAction::BrightnessDelta(60));
        }
    }

    // Navigation keys
    if matches!(
        f,
        "geri" | "geri git" | "geri don" | "back" | "go back"
    ) {
        return Some(SystemAction::KeyBack);
    }
    if matches!(
        f,
        "ana ekran" | "ana ekrana don" | "ana ekrana git" | "home" | "go home"
    ) {
        return Some(SystemAction::KeyHome);
    }
    if matches!(
        f,
        "son uygulamalar" | "son uygulamalari ac" | "acik uygulamalar" | "recents" | "recent apps"
    ) {
        return Some(SystemAction::KeyRecents);
    }

    // Scrolling
    if matches!(
        f,
        "asagi kaydir" | "asagi in" | "asagiya kaydir" | "scroll down" | "swipe up"
    ) {
        return Some(SystemAction::ScrollDown);
    }
    if matches!(
        f,
        "yukari kaydir" | "yukari cik" | "yukariya kaydir" | "scroll up" | "swipe down"
    ) {
        return Some(SystemAction::ScrollUp);
    }

    // Screenshot
    if matches!(
        f,
        "ekran goruntusu al"
            | "ekran goruntusu cek"
            | "ekran goruntusu"
            | "ss al"
            | "screenshot al"
            | "take screenshot"
            | "screenshot"
    ) {
        return Some(SystemAction::Screenshot);
    }

    None
}

pub struct SystemControlSkill;

impl Skill for SystemControlSkill {
    fn name(&self) -> &'static str {
        "system_control"
    }

    fn can_handle(&self, command: &str, _foreground: &str) -> bool {
        parse_system_action(command).is_some()
    }

    fn execute(
        &self,
        command: &str,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        let Some(action) = parse_system_action(command) else {
            return SkillOutcome::PassToLlm(None);
        };

        let run_shell_ok = |cmd: &str, ok_msg: &str| match executor.run_shell(cmd) {
            Ok(_) => SkillOutcome::Handled(ok_msg.to_string()),
            Err(e) => SkillOutcome::PassToLlm(Some(format!("Sistem komutu hatası ({e})."))),
        };

        match action {
            SystemAction::Wifi(true) => {
                callback.on_status(0, "skill", "Wi-Fi açılıyor...");
                run_shell_ok("cmd wifi set-wifi-enabled enabled || svc wifi enable", "Wi-Fi açıldı.")
            }
            SystemAction::Wifi(false) => {
                callback.on_status(0, "skill", "Wi-Fi kapatılıyor...");
                run_shell_ok("cmd wifi set-wifi-enabled disabled || svc wifi disable", "Wi-Fi kapatıldı.")
            }
            SystemAction::Bluetooth(true) => {
                callback.on_status(0, "skill", "Bluetooth açılıyor...");
                run_shell_ok("cmd bluetooth_manager enable || svc bluetooth enable", "Bluetooth açıldı.")
            }
            SystemAction::Bluetooth(false) => {
                callback.on_status(0, "skill", "Bluetooth kapatılıyor...");
                run_shell_ok("cmd bluetooth_manager disable || svc bluetooth disable", "Bluetooth kapatıldı.")
            }
            SystemAction::Flashlight(enable) => {
                let label = if enable { "El feneri açılıyor..." } else { "El feneri kapatılıyor..." };
                callback.on_status(0, "skill", label);
                match executor.run_shell("cmd statusbar click-tile flashlight") {
                    Ok(out) => {
                        let low = out.to_ascii_lowercase();
                        if low.contains("unknown") || low.contains("error") || low.contains("exception") {
                            SkillOutcome::PassToLlm(Some(
                                "cmd statusbar click-tile desteklenmedi; hızlı ayarları açıp El Feneri butonuna bas.".to_string()
                            ))
                        } else {
                            let done = if enable { "El feneri açıldı." } else { "El feneri kapatıldı." };
                            SkillOutcome::Handled(done.to_string())
                        }
                    }
                    Err(e) => SkillOutcome::PassToLlm(Some(format!("El feneri komutu hatası ({e})."))),
                }
            }
            SystemAction::AirplaneMode(true) => {
                callback.on_status(0, "skill", "Uçak modu açılıyor...");
                run_shell_ok("cmd connectivity airplane-mode enable", "Uçak modu açıldı.")
            }
            SystemAction::AirplaneMode(false) => {
                callback.on_status(0, "skill", "Uçak modu kapatılıyor...");
                run_shell_ok("cmd connectivity airplane-mode disable", "Uçak modu kapatıldı.")
            }
            SystemAction::VolumeUp => {
                callback.on_status(0, "skill", "Ses artırılıyor...");
                match executor.press_key(24) {
                    Ok(_) => SkillOutcome::Handled("Ses artırıldı.".to_string()),
                    Err(e) => SkillOutcome::PassToLlm(Some(format!("Ses tuşu hatası ({e})."))),
                }
            }
            SystemAction::VolumeDown => {
                callback.on_status(0, "skill", "Ses kısılıyor...");
                match executor.press_key(25) {
                    Ok(_) => SkillOutcome::Handled("Ses kısıldı.".to_string()),
                    Err(e) => SkillOutcome::PassToLlm(Some(format!("Ses tuşu hatası ({e})."))),
                }
            }
            SystemAction::VolumeMute => {
                callback.on_status(0, "skill", "Ses kapatılıyor...");
                run_shell_ok(
                    "cmd media_session volume --show --stream 3 --set 0 || input keyevent 164",
                    "Ses susturuldu.",
                )
            }
            SystemAction::VolumeMax => {
                callback.on_status(0, "skill", "Ses maksimum yapılıyor...");
                run_shell_ok(
                    "cmd media_session volume --show --stream 3 --set 15",
                    "Ses en yüksek seviyeye getirildi.",
                )
            }
            SystemAction::BrightnessPercent(pct) => {
                let raw_val = ((pct as u32) * 255 / 100).clamp(1, 255);
                callback.on_status(0, "skill", &format!("Parlaklık %{pct} yapılıyor..."));
                let cmd = format!(
                    "settings put system screen_brightness_mode 0 && settings put system screen_brightness {raw_val}"
                );
                run_shell_ok(&cmd, &format!("Parlaklık %{pct} olarak ayarlandı."))
            }
            SystemAction::BrightnessDelta(delta) => {
                let msg = if delta > 0 { "Parlaklık artırılıyor..." } else { "Parlaklık kısılıyor..." };
                callback.on_status(0, "skill", msg);
                let current = executor
                    .run_shell("settings get system screen_brightness")
                    .ok()
                    .and_then(|s| s.trim().parse::<i32>().ok())
                    .unwrap_or(128);
                let next = (current + delta).clamp(15, 255);
                let cmd = format!(
                    "settings put system screen_brightness_mode 0 && settings put system screen_brightness {next}"
                );
                let done = if delta > 0 {
                    "Parlaklık artırıldı."
                } else {
                    "Parlaklık kısıldı."
                };
                run_shell_ok(&cmd, done)
            }
            SystemAction::BrightnessAuto(enable) => {
                let mode = if enable { 1 } else { 0 };
                let done = if enable {
                    "Otomatik parlaklık açıldı."
                } else {
                    "Otomatik parlaklık kapatıldı."
                };
                callback.on_status(0, "skill", done);
                run_shell_ok(&format!("settings put system screen_brightness_mode {mode}"), done)
            }
            SystemAction::KeyBack => {
                callback.on_status(0, "skill", "Geri tuşu");
                match executor.press_key(4) {
                    Ok(_) => SkillOutcome::Handled("Geri gidildi.".to_string()),
                    Err(e) => SkillOutcome::PassToLlm(Some(e)),
                }
            }
            SystemAction::KeyHome => {
                callback.on_status(0, "skill", "Ana ekran");
                match executor.press_key(3) {
                    Ok(_) => SkillOutcome::Handled("Ana ekrana dönüldü.".to_string()),
                    Err(e) => SkillOutcome::PassToLlm(Some(e)),
                }
            }
            SystemAction::KeyRecents => {
                callback.on_status(0, "skill", "Son uygulamalar");
                match executor.press_key(187) {
                    Ok(_) => SkillOutcome::Handled("Son uygulamalar açıldı.".to_string()),
                    Err(e) => SkillOutcome::PassToLlm(Some(e)),
                }
            }
            SystemAction::ScrollDown => {
                callback.on_status(0, "skill", "Aşağı kaydırılıyor...");
                match executor.swipe(500, 1300, 500, 450, 300) {
                    Ok(_) => SkillOutcome::Handled("Aşağı kaydırıldı.".to_string()),
                    Err(e) => SkillOutcome::PassToLlm(Some(e)),
                }
            }
            SystemAction::ScrollUp => {
                callback.on_status(0, "skill", "Yukarı kaydırılıyor...");
                match executor.swipe(500, 450, 500, 1300, 300) {
                    Ok(_) => SkillOutcome::Handled("Yukarı kaydırıldı.".to_string()),
                    Err(e) => SkillOutcome::PassToLlm(Some(e)),
                }
            }
            SystemAction::Screenshot => {
                callback.on_status(0, "skill", "Ekran görüntüsü alınıyor...");
                match executor.press_key(120) {
                    Ok(_) => SkillOutcome::Handled("Ekran görüntüsü alındı.".to_string()),
                    Err(e) => SkillOutcome::PassToLlm(Some(e)),
                }
            }
        }
    }
}
