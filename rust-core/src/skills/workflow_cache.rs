use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::bridge::{DeviceExecutor, StatusCallback};
use crate::skills::{
    escape_android_input_text, is_valid_package_name, normalize_tr, tokenize_tr, Skill,
    SkillContext, SkillOutcome,
};

pub const WORKFLOW_CACHE_SCHEMA_VERSION: u32 = 1;

/// On-disk JSON container (`<filesDir>/workflow_cache.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowCacheFile {
    pub schema_version: u32,
    pub workflows: Vec<LearnedWorkflow>,
}

impl Default for WorkflowCacheFile {
    fn default() -> Self {
        Self {
            schema_version: WORKFLOW_CACHE_SCHEMA_VERSION,
            workflows: Vec::new(),
        }
    }
}

/// A single learned, parameterized, semantic UI workflow.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LearnedWorkflow {
    pub id: String,
    /// Normalized intent template with optional `{slot}` placeholders,
    /// e.g. `"spotify {query} cal"` or `"trendyol {query} ara"`.
    pub intent_pattern: String,
    /// Primary target Android package name.
    pub app_package: String,
    /// Semantic steps executed strictly at 0 tokens.
    pub steps: Vec<SemanticStep>,
    #[serde(default)]
    pub hit_count: u64,
    #[serde(default)]
    pub success_count: u64,
    #[serde(default)]
    pub failure_count: u64,
    #[serde(default)]
    pub last_used_epoch_s: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SemanticStep {
    /// Expected package name for sanity checking (optional for system transitions).
    #[serde(default)]
    pub package: Option<String>,
    /// Semantic target text (`text` attribute in `uiautomator` XML).
    #[serde(default)]
    pub target_text: Option<String>,
    /// Semantic content description (`content-desc` attribute).
    #[serde(default)]
    pub content_desc: Option<String>,
    /// Semantic resource ID (`resource-id` attribute).
    #[serde(default)]
    pub resource_id: Option<String>,
    /// Action to perform on the matched node / screen.
    pub action: SemanticAction,
    /// Optional human-readable label used in `İpucu:` self-healing messages.
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SemanticAction {
    OpenApp { package: String },
    TapSemantic,
    TypeText { text_template: String },
    Scroll { direction: ScrollDirection },
    WaitStable { duration_ms: u32 },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScrollDirection {
    Down,
    Up,
}

/// Match result returned by fuzzy lookup + slot extraction.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowMatch<'a> {
    pub workflow: &'a LearnedWorkflow,
    pub score: f32,
    pub slots: HashMap<String, String>,
}

/// Parsed UI node from `uiautomator` XML (pure `std`, zero XML crate dependency).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiNode {
    pub package: String,
    pub text: String,
    pub content_desc: String,
    pub resource_id: String,
    pub bounds: (i32, i32, i32, i32), // (x1, y1, x2, y2)
    pub clickable: bool,
}

impl UiNode {
    pub fn center(&self) -> (i32, i32) {
        ((self.bounds.0 + self.bounds.2) / 2, (self.bounds.1 + self.bounds.3) / 2)
    }
}

/// Layer 2: Self-Learning Workflow Memory.
pub struct WorkflowCacheSkill {
    store: Mutex<WorkflowCacheFile>,
    threshold: f32,
    store_path: Option<PathBuf>,
}

fn now_epoch_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl WorkflowCacheSkill {
    pub fn new(threshold: f32) -> Self {
        Self {
            store: Mutex::new(WorkflowCacheFile::default()),
            threshold: threshold.clamp(0.1, 1.0),
            store_path: None,
        }
    }

    pub fn from_data_dir(data_dir: Option<&str>, threshold: f32) -> Self {
        let Some(dir) = data_dir.map(str::trim).filter(|s| !s.is_empty()) else {
            return Self::new(threshold);
        };
        let path = Path::new(dir).join("workflow_cache.json");
        let mut skill = Self::load_from_path(&path, threshold).unwrap_or_else(|_| Self::new(threshold));
        skill.store_path = Some(path);
        skill
    }

    pub fn load_from_path(path: &Path, threshold: f32) -> Result<Self, String> {
        if !path.exists() {
            return Ok(Self {
                store: Mutex::new(WorkflowCacheFile::default()),
                threshold: threshold.clamp(0.1, 1.0),
                store_path: Some(path.to_path_buf()),
            });
        }
        let raw = fs::read_to_string(path).map_err(|e| format!("workflow_cache read error: {e}"))?;
        let store: WorkflowCacheFile =
            serde_json::from_str(&raw).map_err(|e| format!("workflow_cache parse error: {e}"))?;
        Ok(Self {
            store: Mutex::new(store),
            threshold: threshold.clamp(0.1, 1.0),
            store_path: Some(path.to_path_buf()),
        })
    }

    pub fn save_to_path(&self, path: &Path) -> Result<(), String> {
        let snapshot = self
            .store
            .lock()
            .map_err(|_| "workflow_cache lock poisoned".to_string())?
            .clone();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let tmp = path.with_extension("json.tmp");
        let body = serde_json::to_string_pretty(&snapshot)
            .map_err(|e| format!("workflow_cache serialize error: {e}"))?;
        fs::write(&tmp, body).map_err(|e| format!("workflow_cache write error: {e}"))?;
        fs::rename(&tmp, path).map_err(|e| format!("workflow_cache rename error: {e}"))?;
        Ok(())
    }

    pub fn learn(&self, mut workflow: LearnedWorkflow) {
        workflow.intent_pattern = normalize_pattern(&workflow.intent_pattern);
        if let Ok(mut guard) = self.store.lock() {
            if let Some(existing) = guard.workflows.iter_mut().find(|w| w.id == workflow.id) {
                *existing = workflow;
            } else {
                guard.workflows.push(workflow);
            }
        }
        if let Some(ref p) = self.store_path {
            let _ = self.save_to_path(p);
        }
    }

    pub fn find_best_match_owned(
        &self,
        prompt: &str,
        current_package: Option<&str>,
    ) -> Option<(String, Vec<SemanticStep>, HashMap<String, String>)> {
        let guard = self.store.lock().ok()?;
        let prompt_tokens = tokenize_tr(prompt);
        if prompt_tokens.is_empty() {
            return None;
        }
        let mut best: Option<(f32, String, Vec<SemanticStep>, HashMap<String, String>)> = None;
        for wf in &guard.workflows {
            let Some((mut score, slots)) = score_and_extract_slots(&wf.intent_pattern, &prompt_tokens) else {
                continue;
            };
            if let Some(cur) = current_package {
                if !wf.app_package.is_empty() && cur.contains(wf.app_package.as_str()) {
                    score = (score + 0.08).min(1.0);
                }
            }
            if score >= self.threshold && best.as_ref().map_or(true, |b| score > b.0) {
                best = Some((score, wf.id.clone(), wf.steps.clone(), slots));
            }
        }
        best.map(|(_, id, steps, slots)| (id, steps, slots))
    }

    fn record_result(&self, workflow_id: &str, succeeded: bool) {
        if let Ok(mut guard) = self.store.lock() {
            if let Some(wf) = guard.workflows.iter_mut().find(|w| w.id == workflow_id) {
                wf.hit_count += 1;
                wf.last_used_epoch_s = now_epoch_s();
                if succeeded {
                    wf.success_count += 1;
                } else {
                    wf.failure_count += 1;
                }
            }
        }
        if let Some(ref p) = self.store_path {
            let _ = self.save_to_path(p);
        }
    }

    fn replay_steps(
        &self,
        workflow_id: &str,
        steps: &[SemanticStep],
        slots: &HashMap<String, String>,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        let mut completed_labels = Vec::new();
        callback.on_status(0, "skill", &format!("Öğrenilmiş akış: {workflow_id}"));

        for (step_idx, step) in steps.iter().enumerate() {
            let step_label = describe_step(step, step_idx);
            let res: Result<(), String> = match &step.action {
                SemanticAction::OpenApp { package } => {
                    if !is_valid_package_name(package) {
                        Err("geçersiz paket adı".to_string())
                    } else {
                        executor.open_app(package).map(|_| ())
                    }
                }
                SemanticAction::WaitStable { duration_ms } => {
                    let capped = (*duration_ms).min(5_000) as u64;
                    std::thread::sleep(std::time::Duration::from_millis(capped));
                    Ok(())
                }
                SemanticAction::Scroll { direction } => match direction {
                    ScrollDirection::Down => executor.swipe(540, 1600, 540, 600, 300).map(|_| ()),
                    ScrollDirection::Up => executor.swipe(540, 600, 540, 1600, 300).map(|_| ()),
                },
                SemanticAction::TapSemantic => match executor.dump_ui_xml() {
                    Ok(xml) => {
                        let nodes = parse_ui_nodes(&xml);
                        if let Some(node) = find_semantic_node(&nodes, step) {
                            let (cx, cy) = node.center();
                            executor.tap(cx, cy).map(|_| ())
                        } else {
                            Err(format!("ekranda hedef bulunamadı ({})", target_summary(step)))
                        }
                    }
                    Err(e) => Err(e),
                },
                SemanticAction::TypeText { text_template } => {
                    let rendered = render_slots(text_template, slots);
                    let _ = escape_android_input_text(&rendered);
                    executor.type_text(&rendered).map(|_| ())
                }
            };

            if let Err(reason) = res {
                self.record_result(workflow_id, false);
                let done = if completed_labels.is_empty() {
                    "Henüz hiçbir adım tamamlanmadı".to_string()
                } else {
                    format!("Tamamlanan: {}", completed_labels.join(" -> "))
                };
                return SkillOutcome::PassToLlm(Some(format!(
                    "İpucu: [workflow={workflow_id} adım#{} başarısız: {reason}] {done}. Kaldığın yerden devam et.",
                    step_idx + 1
                )));
            }
            completed_labels.push(step_label);
        }

        self.record_result(workflow_id, true);
        SkillOutcome::Handled(format!(
            "Öğrenilmiş akış çalıştırıldı ({} adım): {workflow_id}",
            steps.len()
        ))
    }
}

impl Skill for WorkflowCacheSkill {
    fn name(&self) -> &'static str {
        "workflow_cache"
    }

    fn can_handle(&self, command: &str, foreground: &str) -> bool {
        let fg = if foreground.trim().is_empty() { None } else { Some(foreground) };
        self.find_best_match_owned(command, fg).is_some()
    }

    fn execute(
        &self,
        command: &str,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        let Some((id, steps, slots)) = self.find_best_match_owned(command, None) else {
            return SkillOutcome::PassToLlm(None);
        };
        self.replay_steps(&id, &steps, &slots, executor, callback)
    }

    fn execute_with_context(
        &self,
        command: &str,
        ctx: &SkillContext<'_>,
        executor: &dyn DeviceExecutor,
        callback: &dyn StatusCallback,
    ) -> SkillOutcome {
        let fg = if ctx.foreground.trim().is_empty() { None } else { Some(ctx.foreground) };
        let Some((id, steps, slots)) = self.find_best_match_owned(command, fg) else {
            return SkillOutcome::PassToLlm(None);
        };
        self.replay_steps(&id, &steps, &slots, executor, callback)
    }
}

// ---------------------------------------------------------------------------
// Pattern Matching, Slot Extraction & Semantic XML Helpers
// ---------------------------------------------------------------------------

fn normalize_pattern(pattern: &str) -> String {
    pattern
        .split_whitespace()
        .map(|tok| {
            if tok.starts_with('{') && tok.ends_with('}') {
                tok.to_ascii_lowercase()
            } else {
                normalize_tr(tok)
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Scores fuzzy token overlap between `pattern` (which may contain `{query}` slot)
/// and tokenized normalized user prompt, extracting slot text cleanly.
fn score_and_extract_slots(
    pattern: &str,
    prompt_tokens: &[String],
) -> Option<(f32, HashMap<String, String>)> {
    let pat_tokens: Vec<&str> = pattern.split_whitespace().collect();
    if pat_tokens.is_empty() {
        return None;
    }

    let mut fixed_tokens = Vec::new();
    let mut slot_name: Option<String> = None;
    for tok in &pat_tokens {
        if tok.starts_with('{') && tok.ends_with('}') && tok.len() > 2 {
            slot_name = Some(tok[1..tok.len() - 1].to_string());
        } else {
            fixed_tokens.push(normalize_tr(tok));
        }
    }

    let mut matched_fixed = 0usize;
    let mut leftover = Vec::new();
    let mut used_fixed = vec![false; fixed_tokens.len()];

    for pt in prompt_tokens {
        if let Some(pos) = fixed_tokens
            .iter()
            .enumerate()
            .find(|(i, ft)| !used_fixed[*i] && *ft == pt)
            .map(|(i, _)| i)
        {
            used_fixed[pos] = true;
            matched_fixed += 1;
        } else {
            leftover.push(pt.clone());
        }
    }

    if matched_fixed == 0 {
        return None;
    }

    let recall = matched_fixed as f32 / fixed_tokens.len().max(1) as f32;
    let mut slots = HashMap::new();

    let score = if let Some(name) = slot_name {
        if !leftover.is_empty() {
            slots.insert(name, leftover.join(" "));
        }
        // When a workflow has a `{slot}`, leftover tokens are expected (the slot value).
        recall
    } else {
        // Without a slot, penalize extra unmatched prompt tokens (Jaccard overlap).
        let union = fixed_tokens.len() + leftover.len();
        matched_fixed as f32 / union.max(1) as f32
    };

    Some((score, slots))
}

fn render_slots(template: &str, slots: &HashMap<String, String>) -> String {
    let mut out = template.to_string();
    for (k, v) in slots {
        out = out.replace(&format!("{{{k}}}"), v);
    }
    out
}

/// Lightweight XML parser for `uiautomator dump` `<node ... />` lines.
pub fn parse_ui_nodes(xml: &str) -> Vec<UiNode> {
    let mut nodes = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<node ") {
        let after = &rest[start + 6..];
        let Some(end) = after.find('>') else {
            break;
        };
        let attrs = &after[..end];
        let bounds = extract_attr(attrs, "bounds")
            .and_then(|b| parse_bounds(&b))
            .unwrap_or((0, 0, 0, 0));
        nodes.push(UiNode {
            package: extract_attr(attrs, "package").unwrap_or_default(),
            text: extract_attr(attrs, "text").unwrap_or_default(),
            content_desc: extract_attr(attrs, "content-desc").unwrap_or_default(),
            resource_id: extract_attr(attrs, "resource-id").unwrap_or_default(),
            bounds,
            clickable: extract_attr(attrs, "clickable")
                .map(|v| v == "true")
                .unwrap_or(false),
        });
        rest = &after[end + 1..];
    }
    nodes
}

fn extract_attr(attrs: &str, key: &str) -> Option<String> {
    let needle = format!("{key}=\"");
    let start = attrs.find(&needle)? + needle.len();
    let end = attrs[start..].find('"')?;
    Some(
        attrs[start..start + end]
            .replace("&amp;", "&")
            .replace("&quot;", "\"")
            .replace("&lt;", "<")
            .replace("&gt;", ">"),
    )
}

/// Parses `[x1,y1][x2,y2]` into `(x1, y1, x2, y2)`.
fn parse_bounds(s: &str) -> Option<(i32, i32, i32, i32)> {
    let s = s.trim();
    let inner = s.strip_prefix('[')?.strip_suffix(']')?;
    let (p1, p2) = inner.split_once("][")?;
    let (x1, y1) = p1.split_once(',')?;
    let (x2, y2) = p2.split_once(',')?;
    Some((
        x1.parse().ok()?,
        y1.parse().ok()?,
        x2.parse().ok()?,
        y2.parse().ok()?,
    ))
}

/// Ranks UI nodes against a `SemanticStep` by `resource_id`, `content_desc`, and `text`.
/// Resilient to minor layout shifts (ignores stale coordinates completely).
pub fn find_semantic_node<'a>(nodes: &'a [UiNode], step: &SemanticStep) -> Option<&'a UiNode> {
    let want_pkg = step.package.as_deref();
    let want_rid = step.resource_id.as_deref().map(normalize_tr);
    let want_desc = step.content_desc.as_deref().map(normalize_tr);
    let want_text = step.target_text.as_deref().map(normalize_tr);

    nodes
        .iter()
        .filter_map(|n| {
            if let Some(pkg) = want_pkg {
                if !n.package.is_empty() && n.package != pkg {
                    return None;
                }
            }
            let mut score = 0i32;
            if let Some(ref rid) = want_rid {
                let nrid = normalize_tr(&n.resource_id);
                if nrid == *rid {
                    score += 5;
                } else if !rid.is_empty() && nrid.ends_with(rid.as_str()) {
                    score += 4;
                }
            }
            if let Some(ref desc) = want_desc {
                let ndesc = normalize_tr(&n.content_desc);
                if !desc.is_empty() && ndesc == *desc {
                    score += 4;
                } else if !desc.is_empty() && ndesc.contains(desc.as_str()) {
                    score += 2;
                }
            }
            if let Some(ref txt) = want_text {
                let ntxt = normalize_tr(&n.text);
                if !txt.is_empty() && ntxt == *txt {
                    score += 4;
                } else if !txt.is_empty() && ntxt.contains(txt.as_str()) {
                    score += 2;
                }
            }
            if score == 0 {
                return None;
            }
            if n.clickable {
                score += 1;
            }
            Some((score, n))
        })
        .max_by_key(|(score, _)| *score)
        .map(|(_, n)| n)
}

fn target_summary(step: &SemanticStep) -> String {
    step.target_text
        .clone()
        .or_else(|| step.content_desc.clone())
        .or_else(|| step.resource_id.clone())
        .unwrap_or_else(|| "unknown".to_string())
}

fn describe_step(step: &SemanticStep, idx: usize) -> String {
    if let Some(ref l) = step.label {
        return l.clone();
    }
    match &step.action {
        SemanticAction::OpenApp { package } => format!("Aç({package})"),
        SemanticAction::TapSemantic => format!("Dokun({})", target_summary(step)),
        SemanticAction::TypeText { .. } => format!("Yaz(#{})", idx + 1),
        SemanticAction::Scroll { direction } => format!("Kaydır({direction:?})"),
        SemanticAction::WaitStable { duration_ms } => format!("Bekle({duration_ms}ms)"),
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
        log: Mutex<Vec<String>>,
        xml: Mutex<String>,
    }
    impl DeviceExecutor for MockExec {
        fn get_foreground_app(&self) -> Result<String, String> { Ok(String::new()) }
        fn dump_ui_xml(&self) -> Result<String, String> { Ok(self.xml.lock().unwrap().clone()) }
        fn take_screenshot_png(&self) -> Result<Vec<u8>, String> { Ok(vec![]) }
        fn tap(&self, x: i32, y: i32) -> Result<String, String> {
            self.log.lock().unwrap().push(format!("tap:{x},{y}"));
            Ok("ok".into())
        }
        fn long_press(&self, _x: i32, _y: i32, _ms: u32) -> Result<String, String> { Ok("ok".into()) }
        fn swipe(&self, _x1: i32, _y1: i32, _x2: i32, _y2: i32, _ms: u32) -> Result<String, String> { Ok("ok".into()) }
        fn type_text(&self, text: &str) -> Result<String, String> {
            self.log.lock().unwrap().push(format!("type:{text}"));
            Ok("ok".into())
        }
        fn press_key(&self, _keycode: i32) -> Result<String, String> { Ok("ok".into()) }
        fn open_app(&self, pkg: &str) -> Result<String, String> {
            self.log.lock().unwrap().push(format!("open:{pkg}"));
            Ok("ok".into())
        }
        fn run_shell(&self, cmd: &str) -> Result<String, String> {
            self.log.lock().unwrap().push(format!("shell:{cmd}"));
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
    fn replays_learned_semantic_workflow_and_self_heals_on_missing_node() {
        let skill = WorkflowCacheSkill::new(0.7);
        skill.learn(LearnedWorkflow {
            id: "trendyol_search".into(),
            intent_pattern: "trendyol {query} ara".into(),
            app_package: "trendyol.com".into(),
            steps: vec![
                SemanticStep {
                    action: SemanticAction::OpenApp { package: "trendyol.com".into() },
                    package: None, resource_id: None, content_desc: None, target_text: None, label: None,
                },
                SemanticStep {
                    action: SemanticAction::TapSemantic,
                    package: Some("trendyol.com".into()), resource_id: Some("trendyol.com:id/search_box".into()), content_desc: None, target_text: None, label: None,
                },
                SemanticStep {
                    action: SemanticAction::TypeText { text_template: "{query}".into() },
                    package: None, resource_id: None, content_desc: None, target_text: None, label: None,
                },
            ],
            hit_count: 0,
            success_count: 0,
            failure_count: 0,
            last_used_epoch_s: 0,
        });

        let ex = MockExec {
            xml: Mutex::new(r#"<hierarchy><node resource-id="trendyol.com:id/search_box" bounds="[100,100][500,200]" /></hierarchy>"#.into()),
            ..Default::default()
        };
        assert!(skill.can_handle("Trendyol'da kulaklık ara", ""));
        assert!(matches!(skill.execute("Trendyol'da kulaklık ara", &ex, &NoopCb), SkillOutcome::Handled(_)));
        assert_eq!(*ex.log.lock().unwrap(), vec!["open:trendyol.com", "tap:300,150", "type:kulaklik"]);

        // Missing target node -> PassToLlm with İpucu
        let ex_broken = MockExec { xml: Mutex::new("<hierarchy></hierarchy>".into()), ..Default::default() };
        match skill.execute("Trendyol'da kulaklık ara", &ex_broken, &NoopCb) {
            SkillOutcome::PassToLlm(Some(hint)) => assert!(hint.contains("İpucu:") && hint.contains("adım#2")),
            other => panic!("expected PassToLlm with hint, got {other:?}"),
        }
    }
}
