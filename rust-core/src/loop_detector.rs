//! Multi-pattern agent loop detector for RustDive v0.5.0.
//! Detects consecutive identical actions on unchanged screens, A-B-A-B oscillation,
//! and 3-step stagnant UI sequences so the agent injects a recovery hint or aborts early.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepRecord {
    pub step: usize,
    pub screen_hash: u64,
    pub action_key: String,
    pub changed_ui: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoopAction {
    Continue,
    InjectHint(String),
    AbortEarly(String),
}

#[derive(Debug, Clone)]
pub struct LoopDetector {
    history: Vec<StepRecord>,
    hints_issued: usize,
    max_hints: usize,
}

impl Default for LoopDetector {
    fn default() -> Self {
        Self::new(2)
    }
}

impl LoopDetector {
    pub fn new(max_hints: usize) -> Self {
        Self {
            history: Vec::with_capacity(16),
            hints_issued: 0,
            max_hints,
        }
    }

    /// Builds a normalized action key; raw `(x, y)` coords are bucketed to 20px.
    pub fn make_tap_coords_key(x: i32, y: i32) -> String {
        format!("tap:{},{}", x / 20, y / 20)
    }

    pub fn make_tap_id_key(id: u16) -> String {
        format!("tap:{id}")
    }

    pub fn make_type_id_key(id: u16, text: &str) -> String {
        format!("type:{id}:{}", text.trim().to_lowercase())
    }

    pub fn record(
        &mut self,
        step: usize,
        screen_hash_before: u64,
        action_key: String,
        screen_hash_after: u64,
    ) -> LoopAction {
        let changed_ui = screen_hash_after != screen_hash_before;
        self.history.push(StepRecord {
            step,
            screen_hash: screen_hash_before,
            action_key,
            changed_ui,
        });
        self.evaluate()
    }

    fn evaluate(&mut self) -> LoopAction {
        let len = self.history.len();

        // (a) 2 identical consecutive actions on unchanged screen
        if len >= 2 {
            let prev = &self.history[len - 2];
            let curr = &self.history[len - 1];
            if prev.screen_hash == curr.screen_hash
                && prev.action_key == curr.action_key
                && !prev.changed_ui
                && !curr.changed_ui
            {
                if len >= 3 {
                    let p2 = &self.history[len - 3];
                    if p2.screen_hash == curr.screen_hash
                        && p2.action_key == curr.action_key
                        && !p2.changed_ui
                    {
                        return LoopAction::AbortEarly(format!(
                            "Aynı eylem ('{}') değişmeyen ekranda 3 kez tekrarlandı. Erken durduruluyor.",
                            curr.action_key
                        ));
                    }
                }
                return self.hint_or_abort(format!(
                    "Döngü uyarısı: '{}' aynı ekranda 2 kez üst üste denendi ve UI değişmedi. Scroll, back, farklı öğe ID'si veya web_fetch dene.",
                    curr.action_key
                ));
            }
        }

        // (b) A-B-A-B oscillation cycle
        if len >= 4 {
            let a1 = &self.history[len - 4];
            let b1 = &self.history[len - 3];
            let a2 = &self.history[len - 2];
            let b2 = &self.history[len - 1];
            let same_actions = a1.action_key == a2.action_key
                && b1.action_key == b2.action_key
                && a1.action_key != b1.action_key;
            let same_screens =
                a1.screen_hash == a2.screen_hash && b1.screen_hash == b2.screen_hash;
            if same_actions && same_screens {
                return self.hint_or_abort(format!(
                    "Salınım algılandı: '{}' <-> '{}' döngüsü ekranlar arasında tekrarlanıyor. Bu yolu bırakıp back, scroll veya web_fetch kullan.",
                    a1.action_key, b1.action_key
                ));
            }
        }

        // (c) 3 consecutive steps with zero UI change
        if len >= 3 {
            let stagnant = self.history[len - 3..].iter().all(|r| !r.changed_ui);
            if stagnant {
                if len >= 4 && !self.history[len - 4].changed_ui {
                    return LoopAction::AbortEarly(
                        "4 ardışık adımda sıfır UI değişimi; kalan adımları yakmadan erken durduruluyor."
                            .to_string(),
                    );
                }
                return self.hint_or_abort(
                    "3 ardışık adımda ekran hiç değişmedi. Farklı koordinat/ID dene, scroll/back yap veya doğrudan web_fetch ile bilgi al."
                        .to_string(),
                );
            }
        }

        LoopAction::Continue
    }

    fn hint_or_abort(&mut self, msg: String) -> LoopAction {
        if self.hints_issued < self.max_hints {
            self.hints_issued += 1;
            LoopAction::InjectHint(msg)
        } else {
            LoopAction::AbortEarly(format!("Maksimum yönlendirme aşıldı. Son neden: {msg}"))
        }
    }

    pub fn hints_issued(&self) -> usize {
        self.hints_issued
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_consecutive_identical_actions_and_aborts_on_third() {
        let mut det = LoopDetector::new(2);
        assert_eq!(
            det.record(1, 0xAAA, LoopDetector::make_tap_id_key(5), 0xAAA),
            LoopAction::Continue
        );
        match det.record(2, 0xAAA, LoopDetector::make_tap_id_key(5), 0xAAA) {
            LoopAction::InjectHint(msg) => assert!(msg.contains("tap:5")),
            other => panic!("expected InjectHint, got {other:?}"),
        }
        match det.record(3, 0xAAA, LoopDetector::make_tap_id_key(5), 0xAAA) {
            LoopAction::AbortEarly(msg) => assert!(msg.contains("3 kez")),
            other => panic!("expected AbortEarly, got {other:?}"),
        }
    }

    #[test]
    fn detects_abab_oscillation_cycle() {
        let mut det = LoopDetector::new(2);
        assert_eq!(det.record(1, 0x111, "tap:1".into(), 0x222), LoopAction::Continue);
        assert_eq!(det.record(2, 0x222, "back".into(), 0x111), LoopAction::Continue);
        assert_eq!(det.record(3, 0x111, "tap:1".into(), 0x222), LoopAction::Continue);
        match det.record(4, 0x222, "back".into(), 0x111) {
            LoopAction::InjectHint(msg) => assert!(msg.contains("Salınım")),
            other => panic!("expected oscillation InjectHint, got {other:?}"),
        }
    }

    #[test]
    fn detects_three_stagnant_steps_with_different_actions() {
        let mut det = LoopDetector::new(2);
        assert_eq!(det.record(1, 0x555, "tap:1".into(), 0x555), LoopAction::Continue);
        assert_eq!(det.record(2, 0x555, "tap:2".into(), 0x555), LoopAction::Continue);
        match det.record(3, 0x555, "tap:3".into(), 0x555) {
            LoopAction::InjectHint(msg) => assert!(msg.contains("3 ardışık")),
            other => panic!("expected stagnant InjectHint, got {other:?}"),
        }
        match det.record(4, 0x555, "tap:4".into(), 0x555) {
            LoopAction::AbortEarly(msg) => assert!(msg.contains("4 ardışık")),
            other => panic!("expected stagnant AbortEarly, got {other:?}"),
        }
    }

    #[test]
    fn buckets_tap_coords_to_20px_grid() {
        assert_eq!(
            LoopDetector::make_tap_coords_key(105, 212),
            LoopDetector::make_tap_coords_key(118, 219)
        );
        assert_ne!(
            LoopDetector::make_tap_coords_key(100, 200),
            LoopDetector::make_tap_coords_key(140, 200)
        );
    }
}
