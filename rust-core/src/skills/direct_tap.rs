use crate::bridge::{DeviceExecutor, StatusCallback};
use crate::skills::{
    is_compound_command, normalize_command, strip_apostrophe_suffix, turkish_ascii_fold,
    turkish_lower, Skill, SkillOutcome,
};
use crate::xml_pruner::prune_xml;

#[derive(Debug, Clone, PartialEq, Eq)]
enum DirectAction {
    Tap(String),
    Type(String),
}

fn clean_tap_target(raw: &str) -> String {
    let mut s = strip_apostrophe_suffix(raw);
    let low = turkish_lower(&s);
    for suffix in [
        " butonuna",
        " düğmesine",
        " dugmesine",
        " simgesine",
        " ikonuna",
        " seçeneğine",
        " secenegine",
        " tuşuna",
        " tusuna",
        " yazısına",
        " yazisina",
        " öğesine",
        " ogesine",
    ] {
        if let Some(head) = low.strip_suffix(suffix) {
            s = strip_apostrophe_suffix(head);
            break;
        }
    }
    s.trim().to_string()
}

fn looks_like_message_composition(head: &str) -> bool {
    let low = turkish_lower(head);
    // e.g. "Ali'ye merhaba" or "Ahmet'e mesaj" -> multi-step messaging, let LLM handle!
    if low.contains("mesaj") || low.contains("whatsapp") || low.contains("sms") {
        return true;
    }
    for sep in ["'ye ", "'ya ", "'e ", "'a ", "’ye ", "’ya ", "’e ", "’a "] {
        if low.contains(sep) {
            return true;
        }
    }
    false
}

fn parse_direct_action(command: &str) -> Option<DirectAction> {
    let norm = normalize_command(command);
    if norm.is_empty() || is_compound_command(&norm) {
        return None;
    }

    let trimmed_orig = command
        .trim()
        .trim_end_matches(|c: char| matches!(c, '.' | '!' | '?' | ';'));

    // Tap patterns (Turkish & English)
    const TAP_VERBS: &[&str] = &[
        " tıklar mısın",
        " tiklar misin",
        " tıkla",
        " tikla",
        " basar mısın",
        " basar misin",
        " bas",
        " dokun",
        " seç",
        " sec",
    ];
    for verb in TAP_VERBS {
        if let Some(head) = norm.strip_suffix(verb) {
            let target = clean_tap_target(head);
            if !target.is_empty() {
                return Some(DirectAction::Tap(target));
            }
        }
    }
    for prefix in ["tap ", "click ", "press "] {
        if let Some(tail) = norm.strip_prefix(prefix) {
            let target = clean_tap_target(tail);
            if !target.is_empty() {
                return Some(DirectAction::Tap(target));
            }
        }
    }

    // Type patterns (preserve original case for actual text typing!)
    let lower_orig = turkish_lower(trimmed_orig);
    if lower_orig.ends_with(" yaz") {
        let char_len = trimmed_orig.chars().count();
        let head: String = trimmed_orig.chars().take(char_len.saturating_sub(4)).collect();
        let head_trim = head.trim();
        if !head_trim.is_empty() && !looks_like_message_composition(head_trim) {
            let unquoted = head_trim
                .trim_matches(|c: char| matches!(c, '"' | '\'' | '“' | '”'))
                .to_string();
            if !unquoted.is_empty() {
                return Some(DirectAction::Type(unquoted));
            }
        }
    }
    if lower_orig.starts_with("type ") {
        let rest: String = trimmed_orig.chars().skip(5).collect();
        let unquoted = rest
            .trim()
            .trim_matches(|c: char| matches!(c, '"' | '\'' | '“' | '”'))
            .to_string();
        if !unquoted.is_empty() {
            return Some(DirectAction::Type(unquoted));
        }
    }

    None
}

pub struct DirectTapSkill;

impl Skill for DirectTapSkill {
    fn name(&self) -> &'static str {
        "direct_tap"
    }

    fn can_handle(&self, command: &str, _foreground: &str) -> bool {
        parse_direct_action(command).is_some()
    }

    fn execute(
        &self,
        command: &str,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        let Some(action) = parse_direct_action(command) else {
            return SkillOutcome::PassToLlm(None);
        };

        match action {
            DirectAction::Tap(target) => {
                callback.on_status(0, "skill", &format!("Ekranda aranıyor: \"{target}\""));
                let xml = match executor.dump_ui_xml() {
                    Ok(x) => x,
                    Err(e) => {
                        return SkillOutcome::PassToLlm(Some(format!(
                            "UI ağacı okunamadı ({e})."
                        )));
                    }
                };
                let pruned = match prune_xml(&xml) {
                    Ok(p) => p,
                    Err(e) => return SkillOutcome::PassToLlm(Some(e)),
                };

                let target_tr = turkish_lower(&target);
                let target_fold = turkish_ascii_fold(&target);

                // 1) Exact Turkish case-insensitive match (prefer interactive elements).
                let exact_interactive: Vec<_> = pruned
                    .elements
                    .iter()
                    .filter(|e| e.is_interactive() && turkish_lower(&e.label) == target_tr)
                    .collect();
                let chosen = if exact_interactive.len() == 1 {
                    Some(exact_interactive[0])
                } else if exact_interactive.is_empty() {
                    let exact_any: Vec<_> = pruned
                        .elements
                        .iter()
                        .filter(|e| turkish_lower(&e.label) == target_tr)
                        .collect();
                    if exact_any.len() == 1 {
                        Some(exact_any[0])
                    } else {
                        // 2) Exact ASCII-folded match on interactive elements.
                        let fold_exact: Vec<_> = pruned
                            .elements
                            .iter()
                            .filter(|e| {
                                e.is_interactive() && turkish_ascii_fold(&e.label) == target_fold
                            })
                            .collect();
                        if fold_exact.len() == 1 {
                            Some(fold_exact[0])
                        } else if fold_exact.is_empty() {
                            // 3) Unique substring match on interactive elements.
                            let sub: Vec<_> = pruned
                                .elements
                                .iter()
                                .filter(|e| {
                                    e.is_interactive()
                                        && turkish_ascii_fold(&e.label).contains(&target_fold)
                                })
                                .collect();
                            if sub.len() == 1 {
                                Some(sub[0])
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    }
                } else {
                    None
                };

                if let Some(el) = chosen {
                    let (x, y) = el.center;
                    callback.on_status(0, "skill", &format!("Tıklanıyor: \"{}\"", el.label));
                    match executor.tap(x, y) {
                        Ok(_) => SkillOutcome::Handled(format!("\"{}\" öğesine tıklandı.", el.label)),
                        Err(e) => SkillOutcome::PassToLlm(Some(format!("Tıklama hatası ({e})."))),
                    }
                } else {
                    SkillOutcome::PassToLlm(Some(format!(
                        "Ekranda '{}' için tekil öğe bulunamadı.",
                        target
                    )))
                }
            }
            DirectAction::Type(text) => {
                callback.on_status(0, "skill", "Metin alanı kontrol ediliyor...");
                let xml = match executor.dump_ui_xml() {
                    Ok(x) => x,
                    Err(_) => {
                        // If XML dump unavailable, still try typing directly if user asked explicitly.
                        return match executor.type_text(&text) {
                            Ok(_) => SkillOutcome::Handled(format!("\"{text}\" yazıldı.")),
                            Err(e) => SkillOutcome::PassToLlm(Some(e)),
                        };
                    }
                };
                let Ok(pruned) = prune_xml(&xml) else {
                    return SkillOutcome::PassToLlm(None);
                };

                let edits: Vec<_> = pruned
                    .elements
                    .iter()
                    .filter(|e| e.flags.contains(&"edit"))
                    .collect();
                let focused_edit = edits.iter().find(|e| e.flags.contains(&"focus")).copied();

                if focused_edit.is_some() {
                    callback.on_status(0, "skill", &format!("Yazılıyor: \"{text}\""));
                    return match executor.type_text(&text) {
                        Ok(_) => SkillOutcome::Handled(format!("\"{text}\" yazıldı.")),
                        Err(e) => SkillOutcome::PassToLlm(Some(e)),
                    };
                }

                if edits.len() == 1 {
                    let (x, y) = edits[0].center;
                    let _ = executor.tap(x, y);
                    callback.on_status(0, "skill", &format!("Yazılıyor: \"{text}\""));
                    return match executor.type_text(&text) {
                        Ok(_) => SkillOutcome::Handled(format!("\"{text}\" yazıldı.")),
                        Err(e) => SkillOutcome::PassToLlm(Some(e)),
                    };
                }

                SkillOutcome::PassToLlm(Some(
                    "Odaklı veya tekil metin alanı bulunamadı; uygun alana tıklayıp yaz.".to_string(),
                ))
            }
        }
    }
}
