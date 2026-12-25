use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use serde_json::Value;

use crate::bridge::{CancelHandle, DeviceExecutor, RunMetrics, StatusCallback};
use crate::local_engine::LocalDecisionEngine;
use crate::providers::{ArtifactKind, ImageAttachment, LlmProvider, Message, ToolResultMessage};
use crate::skills::SkillOutcome;
use crate::tools::{all_tool_definitions, map_key_to_keycode, parse_action_call, ActionCall, BatchStep};
use crate::xml_pruner::{compress_screenshot_to_jpeg, prune_xml};

pub const PRUNED_UI_TREE_PLACEHOLDER: &str = "[eski ekran ağacı temizlendi]";
pub const PRUNED_SCREENSHOT_PLACEHOLDER: &str = "[eski ekran görüntüsü temizlendi]";
const MAX_SHELL_OUTPUT_CHARS: usize = 3000;
const PRUNED_TOOL_SUMMARY_CHARS: usize = 60;
const LOOP_WARN_THRESHOLD: usize = 3;
const LOOP_ABORT_THRESHOLD: usize = 5;
const SCREENSHOT_MAX_DIM: u32 = 720;
const SCREENSHOT_JPEG_QUALITY: u8 = 60;

pub const SYSTEM_PROMPT: &str = "\
RustDive Android ajanı. Kısa ve verimli ol:
1. Önce open_app veya run_shell (am start, market://, https:// intent) kullan; gerekirse get_ui_tree.
2. Ardışık kesin adımları batch_actions ile tek turda birleştir.
3. Ödeme/silme/gönderme öncesi ask_user sor.
4. Hedef buton (Yükle, Gönder, Kaydet vb.) tıklanıp işlem tamamlanmadan finish çağırma.";

/// Aggressively prunes conversation history to keep token usage flat across turns:
/// 1. Keeps ONLY the single latest `UiTree` or `Screenshot` artifact in full; earlier UI trees
///    and screenshots become one-line placeholders with attached image bytes dropped.
/// 2. Compresses ALL intermediate non-artifact tool results older than the last 2 tool turns
///    into a concise one-line summary.
pub fn prune_context(messages: &mut [Message]) {
    let mut latest_artifact: Option<(usize, usize)> = None;
    let mut tool_msg_indices: Vec<usize> = Vec::new();

    for (msg_idx, msg) in messages.iter().enumerate() {
        if let Message::ToolResults(results) = msg {
            tool_msg_indices.push(msg_idx);
            for (part_idx, res) in results.iter().enumerate() {
                if res.artifact_kind.is_some() {
                    latest_artifact = Some((msg_idx, part_idx));
                }
            }
        }
    }

    let total_tool_turns = tool_msg_indices.len();

    for (turn_rank, &msg_idx) in tool_msg_indices.iter().enumerate() {
        let older_than_two_turns = turn_rank + 2 < total_tool_turns;
        if let Message::ToolResults(results) = &mut messages[msg_idx] {
            for (part_idx, res) in results.iter_mut().enumerate() {
                if let Some(kind) = res.artifact_kind {
                    if Some((msg_idx, part_idx)) != latest_artifact {
                        res.output = match kind {
                            ArtifactKind::UiTree => PRUNED_UI_TREE_PLACEHOLDER.to_string(),
                            ArtifactKind::Screenshot => PRUNED_SCREENSHOT_PLACEHOLDER.to_string(),
                        };
                        res.image = None;
                        res.pruned = true;
                    }
                } else if older_than_two_turns && !res.pruned {
                    let first_line = res
                        .output
                        .lines()
                        .map(str::trim)
                        .find(|l| !l.is_empty())
                        .unwrap_or("ok");
                    let mut chars = first_line.chars();
                    let head: String = chars.by_ref().take(PRUNED_TOOL_SUMMARY_CHARS).collect();
                    let ellipsis = if chars.next().is_some() { "…" } else { "" };
                    res.output = format!("[eski {}: {head}{ellipsis}]", res.name);
                    res.image = None;
                    res.pruned = true;
                }
            }
        }
    }
}

fn canonicalize_json(val: &Value) -> Value {
    match val {
        Value::Object(map) => {
            let sorted: BTreeMap<String, Value> = map
                .iter()
                .map(|(k, v)| (k.clone(), canonicalize_json(v)))
                .collect();
            Value::Object(sorted.into_iter().collect())
        }
        Value::Array(arr) => Value::Array(arr.iter().map(canonicalize_json).collect()),
        other => other.clone(),
    }
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    let mut chars = input.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}\n... (çıktı kısaltıldı)")
    } else {
        head
    }
}

pub struct AgentRunner {
    provider: Box<dyn LlmProvider>,
    executor: Arc<dyn DeviceExecutor>,
    callback: Arc<dyn StatusCallback>,
    cancel: CancelHandle,
    local_engine: Arc<LocalDecisionEngine>,
    max_steps: usize,
    current_ui_coords: HashMap<u32, (i32, i32)>,
    last_call_sig: Option<String>,
    repeat_count: usize,
    metrics: RunMetrics,
}

impl AgentRunner {
    pub fn new(
        provider: Box<dyn LlmProvider>,
        executor: Arc<dyn DeviceExecutor>,
        callback: Arc<dyn StatusCallback>,
        cancel: CancelHandle,
        max_steps: usize,
    ) -> Self {
        Self::with_local_engine(
            provider,
            executor,
            callback,
            cancel,
            max_steps,
            LocalDecisionEngine::default_registry(),
        )
    }

    pub fn with_local_engine(
        provider: Box<dyn LlmProvider>,
        executor: Arc<dyn DeviceExecutor>,
        callback: Arc<dyn StatusCallback>,
        cancel: CancelHandle,
        max_steps: usize,
        local_engine: LocalDecisionEngine,
    ) -> Self {
        Self {
            provider,
            executor,
            callback,
            cancel,
            local_engine: Arc::new(local_engine),
            max_steps: max_steps.clamp(1, 50),
            current_ui_coords: HashMap::new(),
            last_call_sig: None,
            repeat_count: 0,
            metrics: RunMetrics::default(),
        }
    }

    pub fn metrics(&self) -> RunMetrics {
        self.metrics
    }

    async fn run_blocking<T, F>(&self, f: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce(Arc<dyn DeviceExecutor>) -> Result<T, String> + Send + 'static,
    {
        if self.cancel.is_cancelled() {
            return Err("İşlem kullanıcı tarafından durduruldu.".to_string());
        }
        let exec = Arc::clone(&self.executor);
        let handle = tokio::task::spawn_blocking(move || f(exec));
        tokio::select! {
            _ = self.cancel.cancelled() => {
                Err("İşlem kullanıcı tarafından durduruldu.".to_string())
            }
            joined = handle => {
                joined.map_err(|e| format!("İç yürütme hatası: {e}"))?
            }
        }
    }

    async fn wait_cancellable(&self, ms: u64) -> Result<(), String> {
        let mut remaining = ms.min(5000);
        while remaining > 0 {
            if self.cancel.is_cancelled() {
                return Err("İşlem kullanıcı tarafından durduruldu.".to_string());
            }
            let chunk = remaining.min(50);
            tokio::select! {
                _ = self.cancel.cancelled() => {
                    return Err("İşlem kullanıcı tarafından durduruldu.".to_string());
                }
                _ = tokio::time::sleep(Duration::from_millis(chunk)) => {
                    remaining = remaining.saturating_sub(chunk);
                }
            }
        }
        Ok(())
    }

    async fn execute_batch_step(&self, step: u32, batch_step: &BatchStep) -> Result<String, String> {
        match batch_step {
            BatchStep::TapId { id } => {
                let Some(&(x, y)) = self.current_ui_coords.get(id) else {
                    return Err(format!(
                        "Hata: [{id}] ID'si son UI ağacında yok. Önce get_ui_tree() çağırın."
                    ));
                };
                self.callback
                    .on_status(step, "action", &format!("Tıklanıyor: [{id}] ({x},{y})"));
                self.run_blocking(move |ex| ex.tap(x, y)).await
            }
            BatchStep::TapXy { x, y } => {
                let (x, y) = (*x, *y);
                self.callback
                    .on_status(step, "action", &format!("Tıklanıyor: ({x},{y})"));
                self.run_blocking(move |ex| ex.tap(x, y)).await
            }
            BatchStep::LongPress { x, y, ms } => {
                let (x, y, ms) = (*x, *y, *ms);
                self.callback
                    .on_status(step, "action", &format!("Uzun basılıyor: ({x},{y})"));
                self.run_blocking(move |ex| ex.long_press(x, y, ms)).await
            }
            BatchStep::Swipe { x1, y1, x2, y2, ms } => {
                let (x1, y1, x2, y2, ms) = (*x1, *y1, *x2, *y2, *ms);
                self.callback
                    .on_status(step, "action", "Ekran kaydırılıyor...");
                self.run_blocking(move |ex| ex.swipe(x1, y1, x2, y2, ms))
                    .await
            }
            BatchStep::TypeText { text } => {
                let text = text.clone();
                let preview: String = text.chars().take(24).collect();
                self.callback
                    .on_status(step, "action", &format!("Yazılıyor: \"{preview}\""));
                self.run_blocking(move |ex| ex.type_text(&text)).await
            }
            BatchStep::PressKey { key } => {
                let code = map_key_to_keycode(key)?;
                self.callback
                    .on_status(step, "action", &format!("Tuş: {}", key.to_ascii_uppercase()));
                self.run_blocking(move |ex| ex.press_key(code)).await
            }
            BatchStep::OpenApp { package_or_name } => {
                let pkg = package_or_name.clone();
                self.callback
                    .on_status(step, "action", &format!("Açılıyor: {pkg}"));
                self.run_blocking(move |ex| ex.open_app(&pkg)).await
            }
            BatchStep::WaitMs { ms } => {
                self.callback
                    .on_status(step, "wait", &format!("Bekleniyor: {ms} ms"));
                self.wait_cancellable(*ms).await?;
                Ok(format!("{ms} ms beklendi."))
            }
            BatchStep::RunShell { command } => {
                let cmd = command.clone();
                self.callback.on_status(step, "shell", "Shell komutu çalıştırılıyor...");
                let out = self.run_blocking(move |ex| ex.run_shell(&cmd)).await?;
                Ok(truncate_chars(&out, MAX_SHELL_OUTPUT_CHARS))
            }
        }
    }

    pub async fn run(&mut self, command: &str) -> Result<String, String> {
        self.metrics = RunMetrics::default();
        let trimmed = command.trim();
        if trimmed.is_empty() {
            let err = "Komut boş olamaz.".to_string();
            self.callback.on_error(&err);
            return Err(err);
        }

        self.callback.on_status(0, "init", "Başlatılıyor...");

        // Zero-waste Turn 1: ONLY fetch foreground package/activity (no XML, no screenshot).
        let foreground = match self.run_blocking(|ex| ex.get_foreground_app()).await {
            Ok(fg) if !fg.trim().is_empty() => fg.trim().to_string(),
            Ok(_) => "bilinmiyor".to_string(),
            Err(e) if self.cancel.is_cancelled() => {
                self.callback.on_error(&e);
                return Err(e);
            }
            Err(_) => "bilinmiyor".to_string(),
        };

        // 0-Token Local Decision Engine: run registered skills (including chained clauses) BEFORE LLM.
        let local_engine = Arc::clone(&self.local_engine);
        let cmd_for_local = trimmed.to_string();
        let fg_for_local = foreground.clone();
        let cancel_for_local = self.cancel.clone();
        let cb_for_local = Arc::clone(&self.callback);
        let local_outcome = match self
            .run_blocking(move |ex| {
                Ok(local_engine.try_execute_with_cancel(
                    &cmd_for_local,
                    &fg_for_local,
                    &cancel_for_local,
                    ex.as_ref(),
                    cb_for_local.as_ref(),
                ))
            })
            .await
        {
            Ok(outcome) => outcome,
            Err(e) => {
                self.callback.on_error(&e);
                return Err(e);
            }
        };

        if self.cancel.is_cancelled() {
            let err = "İşlem kullanıcı tarafından durduruldu.".to_string();
            self.callback.on_error(&err);
            return Err(err);
        }

        let local_hint = match local_outcome {
            SkillOutcome::Handled(summary) => {
                self.metrics.handled_locally = true;
                self.callback.on_usage(self.metrics);
                self.callback.on_finished(&summary);
                return Ok(summary);
            }
            SkillOutcome::PassToLlm(hint) => hint,
        };

        let tools = all_tool_definitions();
        let initial_user_msg = match local_hint.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(hint) => format!("Komut: {trimmed}\nAktif uygulama: {foreground}\nİpucu: {hint}"),
            None => format!("Komut: {trimmed}\nAktif uygulama: {foreground}"),
        };
        let mut messages = vec![Message::UserText(initial_user_msg)];

        for step in 1..=(self.max_steps as u32) {
            if self.cancel.is_cancelled() {
                let err = "İşlem kullanıcı tarafından durduruldu.".to_string();
                self.callback.on_error(&err);
                return Err(err);
            }

            self.callback.on_status(step, "thinking", "Model düşünüyor...");

            let llm_resp = tokio::select! {
                _ = self.cancel.cancelled() => {
                    let err = "İşlem kullanıcı tarafından durduruldu.".to_string();
                    self.callback.on_error(&err);
                    return Err(err);
                }
                res = self.provider.complete(SYSTEM_PROMPT, &messages, &tools) => {
                    match res {
                        Ok(r) => r,
                        Err(e) => {
                            let msg = e.to_string();
                            self.callback.on_error(&msg);
                            return Err(msg);
                        }
                    }
                }
            };

            self.metrics.api_requests += 1;
            self.metrics.input_tokens = self
                .metrics
                .input_tokens
                .saturating_add(llm_resp.usage.input_tokens);
            self.metrics.output_tokens = self
                .metrics
                .output_tokens
                .saturating_add(llm_resp.usage.output_tokens);
            self.callback.on_usage(self.metrics);

            if llm_resp.tool_calls.is_empty() {
                let summary = llm_resp
                    .text
                    .unwrap_or_else(|| "İşlem tamamlandı.".to_string());
                self.callback.on_finished(&summary);
                return Ok(summary);
            }

            messages.push(Message::Assistant {
                text: llm_resp.text.clone(),
                reasoning_content: llm_resp.reasoning_content.clone(),
                tool_calls: llm_resp.tool_calls.clone(),
            });

            let mut results = Vec::with_capacity(llm_resp.tool_calls.len());

            for call in &llm_resp.tool_calls {
                if self.cancel.is_cancelled() {
                    let err = "İşlem kullanıcı tarafından durduruldu.".to_string();
                    self.callback.on_error(&err);
                    return Err(err);
                }

                // Loop guard on consecutive identical tool calls.
                let sig = format!("{}::{}", call.name, canonicalize_json(&call.arguments));
                if self.last_call_sig.as_deref() == Some(sig.as_str()) {
                    self.repeat_count += 1;
                } else {
                    self.last_call_sig = Some(sig);
                    self.repeat_count = 1;
                }

                if self.repeat_count >= LOOP_ABORT_THRESHOLD {
                    let err = format!(
                        "Döngü koruması: '{}' aracı aynı argümanlarla art arda {} kez çağrıldı. İşlem durduruldu.",
                        call.name, self.repeat_count
                    );
                    self.callback.on_error(&err);
                    return Err(err);
                }

                let action = match parse_action_call(&call.name, &call.arguments) {
                    Ok(a) => a,
                    Err(e) => {
                        results.push(ToolResultMessage {
                            call_id: call.id.clone(),
                            name: call.name.clone(),
                            output: format!("Hata: {e}"),
                            image: None,
                            artifact_kind: None,
                            pruned: false,
                        });
                        continue;
                    }
                };

                let mut artifact_kind = None;
                let mut image = None;

                let mut output = match action {
                    ActionCall::Finish { summary } => {
                        self.callback.on_finished(&summary);
                        return Ok(summary);
                    }
                    ActionCall::GetUiTree => {
                        self.callback.on_status(step, "ui", "Ekran ağacı okunuyor...");
                        match self.run_blocking(|ex| ex.dump_ui_xml()).await {
                            Ok(raw_xml) => match prune_xml(&raw_xml) {
                                Ok(pruned) => {
                                    self.current_ui_coords = pruned.coords;
                                    artifact_kind = Some(ArtifactKind::UiTree);
                                    pruned.text
                                }
                                Err(e) => format!("Hata: {e}"),
                            },
                            Err(e) if self.cancel.is_cancelled() => {
                                self.callback.on_error(&e);
                                return Err(e);
                            }
                            Err(e) => format!("Hata: {e}"),
                        }
                    }
                    ActionCall::TakeScreenshot => {
                        if !self.provider.supports_vision() {
                            format!(
                                "Hata: Aktif model ({}) görsel (vision) desteklemiyor. Bunun yerine get_ui_tree() kullanın.",
                                self.provider.model_id()
                            )
                        } else {
                            self.callback
                                .on_status(step, "vision", "Ekran görüntüsü alınıyor...");
                            match self.run_blocking(|ex| ex.take_screenshot_png()).await {
                                Ok(png_bytes) => {
                                    match compress_screenshot_to_jpeg(
                                        &png_bytes,
                                        SCREENSHOT_MAX_DIM,
                                        SCREENSHOT_JPEG_QUALITY,
                                    ) {
                                        Ok((jpeg_bytes, w, h)) => {
                                            let encoded = BASE64_STANDARD.encode(&jpeg_bytes);
                                            image = Some(ImageAttachment {
                                                mime_type: "image/jpeg".to_string(),
                                                data_base64: encoded,
                                            });
                                            artifact_kind = Some(ArtifactKind::Screenshot);
                                            format!(
                                                "Ekran görüntüsü alındı ({w}x{h}, JPEG q={SCREENSHOT_JPEG_QUALITY})."
                                            )
                                        }
                                        Err(e) => format!("Hata: {e}"),
                                    }
                                }
                                Err(e) if self.cancel.is_cancelled() => {
                                    self.callback.on_error(&e);
                                    return Err(e);
                                }
                                Err(e) => format!("Hata: {e}"),
                            }
                        }
                    }
                    ActionCall::TapId { id } => {
                        if let Some(&(x, y)) = self.current_ui_coords.get(&id) {
                            self.callback.on_status(
                                step,
                                "action",
                                &format!("Tıklanıyor: [{id}] ({x},{y})"),
                            );
                            match self.run_blocking(move |ex| ex.tap(x, y)).await {
                                Ok(s) => s,
                                Err(e) if self.cancel.is_cancelled() => {
                                    self.callback.on_error(&e);
                                    return Err(e);
                                }
                                Err(e) => format!("Hata: {e}"),
                            }
                        } else {
                            format!(
                                "Hata: [{id}] ID'si son UI ağacında bulunamadı. Önce get_ui_tree() çağırın."
                            )
                        }
                    }
                    ActionCall::TapXy { x, y } => {
                        self.callback
                            .on_status(step, "action", &format!("Tıklanıyor: ({x},{y})"));
                        match self.run_blocking(move |ex| ex.tap(x, y)).await {
                            Ok(s) => s,
                            Err(e) if self.cancel.is_cancelled() => {
                                self.callback.on_error(&e);
                                return Err(e);
                            }
                            Err(e) => format!("Hata: {e}"),
                        }
                    }
                    ActionCall::LongPress { x, y, ms } => {
                        self.callback
                            .on_status(step, "action", &format!("Uzun basılıyor: ({x},{y})"));
                        match self.run_blocking(move |ex| ex.long_press(x, y, ms)).await {
                            Ok(s) => s,
                            Err(e) if self.cancel.is_cancelled() => {
                                self.callback.on_error(&e);
                                return Err(e);
                            }
                            Err(e) => format!("Hata: {e}"),
                        }
                    }
                    ActionCall::Swipe { x1, y1, x2, y2, ms } => {
                        self.callback.on_status(step, "action", "Ekran kaydırılıyor...");
                        match self
                            .run_blocking(move |ex| ex.swipe(x1, y1, x2, y2, ms))
                            .await
                        {
                            Ok(s) => s,
                            Err(e) if self.cancel.is_cancelled() => {
                                self.callback.on_error(&e);
                                return Err(e);
                            }
                            Err(e) => format!("Hata: {e}"),
                        }
                    }
                    ActionCall::TypeText { text } => {
                        let preview: String = text.chars().take(24).collect();
                        self.callback
                            .on_status(step, "action", &format!("Yazılıyor: \"{preview}\""));
                        match self.run_blocking(move |ex| ex.type_text(&text)).await {
                            Ok(s) => s,
                            Err(e) if self.cancel.is_cancelled() => {
                                self.callback.on_error(&e);
                                return Err(e);
                            }
                            Err(e) => format!("Hata: {e}"),
                        }
                    }
                    ActionCall::PressKey { key } => {
                        let code = match map_key_to_keycode(&key) {
                            Ok(c) => c,
                            Err(e) => {
                                results.push(ToolResultMessage {
                                    call_id: call.id.clone(),
                                    name: call.name.clone(),
                                    output: format!("Hata: {e}"),
                                    image: None,
                                    artifact_kind: None,
                                    pruned: false,
                                });
                                continue;
                            }
                        };
                        self.callback.on_status(
                            step,
                            "action",
                            &format!("Tuş: {}", key.to_ascii_uppercase()),
                        );
                        match self.run_blocking(move |ex| ex.press_key(code)).await {
                            Ok(s) => s,
                            Err(e) if self.cancel.is_cancelled() => {
                                self.callback.on_error(&e);
                                return Err(e);
                            }
                            Err(e) => format!("Hata: {e}"),
                        }
                    }
                    ActionCall::OpenApp { package_or_name } => {
                        self.callback
                            .on_status(step, "action", &format!("Açılıyor: {package_or_name}"));
                        match self
                            .run_blocking(move |ex| ex.open_app(&package_or_name))
                            .await
                        {
                            Ok(s) => s,
                            Err(e) if self.cancel.is_cancelled() => {
                                self.callback.on_error(&e);
                                return Err(e);
                            }
                            Err(e) => format!("Hata: {e}"),
                        }
                    }
                    ActionCall::RunShell { command } => {
                        self.callback
                            .on_status(step, "shell", "Shell komutu çalıştırılıyor...");
                        match self.run_blocking(move |ex| ex.run_shell(&command)).await {
                            Ok(s) => truncate_chars(&s, MAX_SHELL_OUTPUT_CHARS),
                            Err(e) if self.cancel.is_cancelled() => {
                                self.callback.on_error(&e);
                                return Err(e);
                            }
                            Err(e) => format!("Hata: {e}"),
                        }
                    }
                    ActionCall::BatchActions { actions } => {
                        let mut step_logs = Vec::with_capacity(actions.len());
                        for (idx, sub_step) in actions.iter().enumerate() {
                            if self.cancel.is_cancelled() {
                                let err = "İşlem kullanıcı tarafından durduruldu.".to_string();
                                self.callback.on_error(&err);
                                return Err(err);
                            }
                            match self.execute_batch_step(step, sub_step).await {
                                Ok(msg) => step_logs.push(format!("{}. OK: {msg}", idx + 1)),
                                Err(e) if self.cancel.is_cancelled() => {
                                    self.callback.on_error(&e);
                                    return Err(e);
                                }
                                Err(e) => {
                                    step_logs.push(format!("{}. HATA: {e} (kalan adımlar durduruldu)", idx + 1));
                                    break;
                                }
                            }
                        }
                        step_logs.join("\n")
                    }
                    ActionCall::WaitMs { ms } => {
                        self.callback
                            .on_status(step, "wait", &format!("Bekleniyor: {ms} ms"));
                        if let Err(e) = self.wait_cancellable(ms).await {
                            self.callback.on_error(&e);
                            return Err(e);
                        }
                        format!("{ms} ms beklendi.")
                    }
                    ActionCall::AskUser { question } => {
                        self.callback.on_status(step, "ask", &question);
                        match self.run_blocking(move |ex| ex.ask_user(&question)).await {
                            Ok(reply) => format!("Kullanıcı yanıtı: {reply}"),
                            Err(e) if self.cancel.is_cancelled() => {
                                self.callback.on_error(&e);
                                return Err(e);
                            }
                            Err(e) => format!("Hata: {e}"),
                        }
                    }
                    ActionCall::ComputeChessMove {
                        fen,
                        bounds,
                        black_at_bottom,
                    } => {
                        self.callback
                            .on_status(step, "chess", "Satranç motoru hesaplıyor...");
                        match self
                            .run_blocking(move |_| {
                                crate::skills::chess::compute_move_for_tool(
                                    &fen,
                                    bounds.as_deref(),
                                    black_at_bottom,
                                )
                            })
                            .await
                        {
                            Ok(out) => out,
                            Err(e) => format!("Hata: {e}"),
                        }
                    }
                };

                if self.repeat_count >= LOOP_WARN_THRESHOLD {
                    output.push_str(&format!(
                        "\n[Uyarı: Aynı araç çağrısı art arda {} kez yapıldı. Farklı bir yöntem deneyin.]",
                        self.repeat_count
                    ));
                }

                results.push(ToolResultMessage {
                    call_id: call.id.clone(),
                    name: call.name.clone(),
                    output,
                    image,
                    artifact_kind,
                    pruned: false,
                });
            }

            messages.push(Message::ToolResults(results));
            prune_context(&mut messages);
        }

        let err = format!(
            "Maksimum adım sınırına ({}) ulaşıldı.",
            self.max_steps
        );
        self.callback.on_error(&err);
        Err(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::{LlmResponse, ProviderError, TokenUsage, ToolCall};
    use crate::skills::play_store::PlayStoreSkill;
    use crate::tools::ToolDefinition;
    use async_trait::async_trait;
    use image::{ImageFormat, Rgba, RgbaImage};
    use serde_json::json;
    use std::collections::VecDeque;
    use std::io::Cursor;
    use std::sync::Mutex;

    struct MockProvider {
        model: String,
        vision: bool,
        responses: Mutex<VecDeque<LlmResponse>>,
        recorded_histories: Arc<Mutex<Vec<Vec<Message>>>>,
        recorded_prompts: Arc<Mutex<Vec<String>>>,
    }

    impl MockProvider {
        fn new(
            model: &str,
            vision: bool,
            responses: VecDeque<LlmResponse>,
            recorded_histories: Arc<Mutex<Vec<Vec<Message>>>>,
        ) -> Self {
            Self {
                model: model.to_string(),
                vision,
                responses: Mutex::new(responses),
                recorded_histories,
                recorded_prompts: Arc::new(Mutex::new(Vec::new())),
            }
        }
    }

    #[async_trait]
    impl LlmProvider for MockProvider {
        fn name(&self) -> &'static str {
            "mock"
        }
        fn model_id(&self) -> &str {
            &self.model
        }
        fn supports_vision(&self) -> bool {
            self.vision
        }
        async fn complete(
            &self,
            system_prompt: &str,
            messages: &[Message],
            _tools: &[ToolDefinition],
        ) -> Result<LlmResponse, ProviderError> {
            self.recorded_prompts
                .lock()
                .unwrap()
                .push(system_prompt.to_string());
            self.recorded_histories.lock().unwrap().push(messages.to_vec());
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| ProviderError::Parse("no mock response left".to_string()))
        }
    }

    #[derive(Default)]
    struct MockDevice {
        log: Mutex<Vec<String>>,
        xml: Mutex<String>,
        screenshot_bytes: Mutex<Vec<u8>>,
        fail_tap_at: Mutex<Option<i32>>,
        ask_reply: Mutex<String>,
        shell_reply: Mutex<String>,
    }

    impl DeviceExecutor for MockDevice {
        fn get_foreground_app(&self) -> Result<String, String> {
            self.log.lock().unwrap().push("get_foreground_app".to_string());
            Ok("com.android.launcher3/.Launcher".to_string())
        }
        fn dump_ui_xml(&self) -> Result<String, String> {
            self.log.lock().unwrap().push("dump_ui_xml".to_string());
            Ok(self.xml.lock().unwrap().clone())
        }
        fn take_screenshot_png(&self) -> Result<Vec<u8>, String> {
            self.log.lock().unwrap().push("take_screenshot_png".to_string());
            Ok(self.screenshot_bytes.lock().unwrap().clone())
        }
        fn tap(&self, x: i32, y: i32) -> Result<String, String> {
            if *self.fail_tap_at.lock().unwrap() == Some(x) {
                return Err("tap failed".to_string());
            }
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
            Ok(format!("opened {package_or_name}"))
        }
        fn run_shell(&self, command: &str) -> Result<String, String> {
            self.log.lock().unwrap().push(format!("run_shell:{command}"));
            let reply = self.shell_reply.lock().unwrap().clone();
            Ok(if reply.is_empty() { "shell-ok".to_string() } else { reply })
        }
        fn ask_user(&self, question: &str) -> Result<String, String> {
            self.log.lock().unwrap().push(format!("ask_user:{question}"));
            Ok(self.ask_reply.lock().unwrap().clone())
        }
    }

    #[derive(Default)]
    struct MockStatus {
        finished: Mutex<Option<String>>,
        errors: Mutex<Vec<String>>,
        usages: Mutex<Vec<RunMetrics>>,
    }

    impl StatusCallback for MockStatus {
        fn on_status(&self, _step: u32, _phase: &str, _message: &str) {}
        fn on_usage(&self, metrics: RunMetrics) {
            self.usages.lock().unwrap().push(metrics);
        }
        fn on_finished(&self, summary: &str) {
            *self.finished.lock().unwrap() = Some(summary.to_string());
        }
        fn on_error(&self, error: &str) {
            self.errors.lock().unwrap().push(error.to_string());
        }
    }

    fn sample_png() -> Vec<u8> {
        let img = RgbaImage::from_pixel(1000, 2000, Rgba([10, 20, 30, 255]));
        let mut buf = Vec::new();
        img.write_to(&mut Cursor::new(&mut buf), ImageFormat::Png).unwrap();
        buf
    }

    #[tokio::test]
    async fn local_decision_engine_solves_commands_with_zero_llm_calls() {
        let histories = Arc::new(Mutex::new(Vec::new()));
        let provider = Box::new(MockProvider::new(
            "deepseek-chat",
            false,
            VecDeque::new(), // Empty! Any LLM call would fail!
            Arc::clone(&histories),
        ));
        let device = Arc::new(MockDevice::default());
        let status = Arc::new(MockStatus::default());

        let mut runner = AgentRunner::new(provider, device.clone(), status.clone(), CancelHandle::new(), 10);
        let res = runner.run("WhatsApp'ı aç").await.unwrap();
        assert!(res.contains("açıldı"));
        assert!(histories.lock().unwrap().is_empty(), "LLM must NOT be called (0 tokens)");
        assert_eq!(runner.metrics().api_requests, 0);
        assert!(runner.metrics().handled_locally);
        assert_eq!(runner.metrics().format_badge(), "0 token · Yerel");
        assert_eq!(
            status.usages.lock().unwrap().last().map(RunMetrics::format_badge),
            Some("0 token · Yerel".to_string())
        );
        assert_eq!(
            *device.log.lock().unwrap(),
            vec!["get_foreground_app", "open_app:com.whatsapp"]
        );
    }

    #[tokio::test]
    async fn skill_handoff_passes_hint_into_turn_1_for_llm() {
        let histories = Arc::new(Mutex::new(Vec::new()));
        let provider = Box::new(MockProvider::new(
            "gemini-2.5-flash-lite",
            true,
            VecDeque::from([LlmResponse {
                text: None,
                reasoning_content: None,
                tool_calls: vec![ToolCall {
                    id: "1".into(),
                    name: "finish".into(),
                    arguments: json!({"summary": "Doğru uygulama yüklendi."}),
                    thought_signature: None,
                }],
                usage: TokenUsage::default(),
            }]),
            Arc::clone(&histories),
        ));
        let device = Arc::new(MockDevice {
            xml: Mutex::new(
                r#"<hierarchy>
                    <node class="android.widget.Button" text="Yükle" clickable="true" bounds="[100,200][300,300]" />
                    <node class="android.widget.Button" text="Yükle" clickable="true" bounds="[100,500][300,600]" />
                </hierarchy>"#
                    .to_string(),
            ),
            ..Default::default()
        });

        let mut engine = LocalDecisionEngine::empty();
        engine.register(Box::new(PlayStoreSkill::with_wait(Duration::ZERO)));

        let mut runner = AgentRunner::with_local_engine(
            provider,
            device,
            Arc::new(MockStatus::default()),
            CancelHandle::new(),
            5,
            engine,
        );
        let res = runner.run("Satranç oyunu indir").await.unwrap();
        assert_eq!(res, "Doğru uygulama yüklendi.");

        let h = histories.lock().unwrap();
        assert_eq!(h.len(), 1);
        match &h[0][0] {
            Message::UserText(s) => assert!(s.contains("İpucu: Play Store"), "got: {s}"),
            _ => panic!("expected UserText with skill hint"),
        }
    }

    #[tokio::test]
    async fn zero_waste_turn_1_opens_app_without_xml_or_screenshot() {
        let histories = Arc::new(Mutex::new(Vec::new()));
        let provider = Box::new(MockProvider::new(
            "deepseek-chat",
            false,
            VecDeque::from([
                LlmResponse {
                    text: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCall {
                        id: "1".into(),
                        name: "open_app".into(),
                        arguments: json!({"package_or_name": "com.android.settings"}),
                        thought_signature: None,
                    }],
                    usage: TokenUsage {
                        input_tokens: 700,
                        output_tokens: 80,
                    },
                },
                LlmResponse {
                    text: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCall {
                        id: "2".into(),
                        name: "finish".into(),
                        arguments: json!({"summary": "Pil kullanımı kontrol edildi."}),
                        thought_signature: None,
                    }],
                    usage: TokenUsage {
                        input_tokens: 500,
                        output_tokens: 60,
                    },
                },
            ]),
            Arc::clone(&histories),
        ));
        let prompts = Arc::clone(&provider.recorded_prompts);
        let device = Arc::new(MockDevice::default());
        let status = Arc::new(MockStatus::default());

        // Compound command naturally passes LocalDecisionEngine to LLM with zero XML/screenshot on Turn 1.
        let mut runner = AgentRunner::new(provider, device.clone(), status.clone(), CancelHandle::new(), 10);
        let res = runner.run("Ayarları açıp pil kullanımını kontrol et").await.unwrap();
        assert_eq!(res, "Pil kullanımı kontrol edildi.");
        assert_eq!(runner.metrics().api_requests, 2);
        assert_eq!(runner.metrics().input_tokens, 1200);
        assert_eq!(runner.metrics().output_tokens, 140);
        assert!(!runner.metrics().handled_locally);
        assert_eq!(runner.metrics().format_badge(), "2 istek · 1.2K in / 140 out");
        assert_eq!(
            status.usages.lock().unwrap().last().map(RunMetrics::format_badge),
            Some("2 istek · 1.2K in / 140 out".to_string())
        );

        let recorded_prompts = prompts.lock().unwrap();
        assert_eq!(recorded_prompts.len(), 2);
        assert_eq!(recorded_prompts[0], SYSTEM_PROMPT);
        assert_eq!(recorded_prompts[1], SYSTEM_PROMPT);

        assert_eq!(
            *device.log.lock().unwrap(),
            vec!["get_foreground_app", "open_app:com.android.settings"]
        );

        let first_turn = &histories.lock().unwrap()[0];
        assert_eq!(first_turn.len(), 1);
        match &first_turn[0] {
            Message::UserText(s) => {
                assert!(s.contains("Komut: Ayarları açıp pil kullanımını kontrol et"));
                assert!(s.contains("com.android.launcher3/.Launcher"));
                assert!(!s.contains("<hierarchy"));
            }
            _ => panic!("expected UserText on turn 1"),
        }
    }

    #[tokio::test]
    async fn ui_tree_tap_id_and_context_pruning_for_trees_screenshots_and_old_tools() {
        let histories = Arc::new(Mutex::new(Vec::new()));
        let provider = Box::new(MockProvider::new(
            "gemini-2.5-flash-lite",
            true,
            VecDeque::from([
                LlmResponse {
                    text: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCall {
                        id: "0".into(),
                        name: "run_shell".into(),
                        arguments: json!({"command": "pm list packages"}),
                        thought_signature: None,
                    }],
                    usage: TokenUsage::default(),
                },
                LlmResponse {
                    text: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCall {
                        id: "1".into(),
                        name: "get_ui_tree".into(),
                        arguments: json!({}),
                        thought_signature: None,
                    }],
                    usage: TokenUsage::default(),
                },
                LlmResponse {
                    text: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCall {
                        id: "2".into(),
                        name: "tap_id".into(),
                        arguments: json!({"id": 1}),
                        thought_signature: None,
                    }],
                    usage: TokenUsage::default(),
                },
                LlmResponse {
                    text: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCall {
                        id: "3".into(),
                        name: "take_screenshot".into(),
                        arguments: json!({}),
                        thought_signature: None,
                    }],
                    usage: TokenUsage::default(),
                },
                LlmResponse {
                    text: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCall {
                        id: "4".into(),
                        name: "get_ui_tree".into(),
                        arguments: json!({}),
                        thought_signature: None,
                    }],
                    usage: TokenUsage::default(),
                },
                LlmResponse {
                    text: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCall {
                        id: "5".into(),
                        name: "finish".into(),
                        arguments: json!({"summary": "Tamam"}),
                        thought_signature: None,
                    }],
                    usage: TokenUsage::default(),
                },
            ]),
            Arc::clone(&histories),
        ));

        let device = Arc::new(MockDevice {
            xml: Mutex::new(
                r#"<hierarchy><node class="android.widget.Button" text="Wi-Fi" clickable="true" bounds="[100,200][300,400]" /></hierarchy>"#.to_string(),
            ),
            screenshot_bytes: Mutex::new(sample_png()),
            shell_reply: Mutex::new("package:com.a\npackage:com.b\npackage:com.c\n".repeat(40)),
            ..Default::default()
        });
        let status = Arc::new(MockStatus::default());

        let mut runner = AgentRunner::with_local_engine(
            provider,
            device.clone(),
            status,
            CancelHandle::new(),
            10,
            LocalDecisionEngine::empty(),
        );
        assert_eq!(runner.run("Ağ ayarlarını incele").await.unwrap(), "Tamam");

        // Verify tap_id resolved center (200, 300).
        assert!(device.log.lock().unwrap().contains(&"tap:200,300".to_string()));

        // Inspect history sent on final turn.
        let final_hist = histories.lock().unwrap().last().unwrap().clone();
        let mut all_tool_results = Vec::new();
        let mut artifact_outputs = Vec::new();
        for msg in &final_hist {
            if let Message::ToolResults(rs) = msg {
                for r in rs {
                    all_tool_results.push(r.clone());
                    if r.artifact_kind.is_some() {
                        artifact_outputs.push((r.output.clone(), r.image.is_some(), r.pruned));
                    }
                }
            }
        }

        // Turn 0 (run_shell) and Turn 2 (tap_id) are >2 turns old -> compressed to single line!
        assert!(all_tool_results[0].pruned);
        assert!(all_tool_results[0].output.starts_with("[eski run_shell:"));
        assert!(!all_tool_results[0].output.contains('\n'));
        assert!(all_tool_results[2].pruned);
        assert!(all_tool_results[2].output.starts_with("[eski tap_id:"));

        // Earlier UI tree and screenshot are pruned; latest UI tree remains full.
        assert_eq!(artifact_outputs.len(), 3);
        assert_eq!(artifact_outputs[0], (PRUNED_UI_TREE_PLACEHOLDER.to_string(), false, true));
        assert_eq!(artifact_outputs[1], (PRUNED_SCREENSHOT_PLACEHOLDER.to_string(), false, true));
        assert!(artifact_outputs[2].0.contains("Wi-Fi"));
        assert!(!artifact_outputs[2].2);
    }

    #[tokio::test]
    async fn text_only_model_rejects_screenshot_without_calling_device() {
        let histories = Arc::new(Mutex::new(Vec::new()));
        let provider = Box::new(MockProvider::new(
            "deepseek-chat",
            false,
            VecDeque::from([
                LlmResponse {
                    text: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCall {
                        id: "1".into(),
                        name: "take_screenshot".into(),
                        arguments: json!({}),
                        thought_signature: None,
                    }],
                    usage: TokenUsage::default(),
                },
                LlmResponse {
                    text: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCall {
                        id: "2".into(),
                        name: "finish".into(),
                        arguments: json!({"summary": "Bitti"}),
                        thought_signature: None,
                    }],
                    usage: TokenUsage::default(),
                },
            ]),
            Arc::clone(&histories),
        ));
        let device = Arc::new(MockDevice::default());
        let mut runner = AgentRunner::new(provider, device.clone(), Arc::new(MockStatus::default()), CancelHandle::new(), 5);
        assert_eq!(runner.run("Haritadaki simgeyi incele").await.unwrap(), "Bitti");

        assert!(!device.log.lock().unwrap().contains(&"take_screenshot_png".to_string()));
        let hist2 = &histories.lock().unwrap()[1];
        match &hist2[2] {
            Message::ToolResults(rs) => {
                assert!(rs[0].output.contains("vision"));
                assert!(rs[0].output.contains("deepseek-chat"));
            }
            _ => panic!("expected tool result"),
        }
    }

    #[tokio::test]
    async fn batch_actions_executes_in_order_and_stops_on_error() {
        let histories = Arc::new(Mutex::new(Vec::new()));
        let provider = Box::new(MockProvider::new(
            "deepseek-chat",
            false,
            VecDeque::from([
                LlmResponse {
                    text: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCall {
                        id: "1".into(),
                        name: "batch_actions".into(),
                        arguments: json!({
                            "actions": [
                                { "action": "tap_xy", "x": 10, "y": 20 },
                                { "action": "type_text", "text": "İstanbul hava" },
                                { "action": "tap_xy", "x": 999, "y": 20 },
                                { "action": "press_key", "key": "ENTER" }
                            ]
                        }),
                        thought_signature: None,
                    }],
                    usage: TokenUsage::default(),
                },
                LlmResponse {
                    text: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCall {
                        id: "2".into(),
                        name: "finish".into(),
                        arguments: json!({"summary": "Kısmen çalıştı"}),
                        thought_signature: None,
                    }],
                    usage: TokenUsage::default(),
                },
            ]),
            Arc::clone(&histories),
        ));
        let device = Arc::new(MockDevice {
            fail_tap_at: Mutex::new(Some(999)),
            ..Default::default()
        });
        let mut runner = AgentRunner::new(provider, device.clone(), Arc::new(MockStatus::default()), CancelHandle::new(), 5);
        runner.run("Ara").await.unwrap();

        let log = device.log.lock().unwrap().clone();
        assert_eq!(log, vec!["get_foreground_app", "tap:10,20", "type_text:İstanbul hava"]);
        let hist2 = &histories.lock().unwrap()[1];
        match &hist2[2] {
            Message::ToolResults(rs) => {
                assert!(rs[0].output.contains("3. HATA"));
            }
            _ => panic!("expected batch result"),
        }
    }

    #[tokio::test]
    async fn loop_guard_aborts_repeated_identical_calls() {
        let mut resps = VecDeque::new();
        for i in 0..6 {
            resps.push_back(LlmResponse {
                text: None,
                reasoning_content: None,
                tool_calls: vec![ToolCall {
                    id: format!("{i}"),
                    name: "press_key".into(),
                    arguments: json!({"key": "BACK"}),
                    thought_signature: None,
                }],
                usage: TokenUsage::default(),
            });
        }
        let provider = Box::new(MockProvider::new(
            "deepseek-chat",
            false,
            resps,
            Arc::new(Mutex::new(Vec::new())),
        ));
        let mut runner = AgentRunner::new(provider, Arc::new(MockDevice::default()), Arc::new(MockStatus::default()), CancelHandle::new(), 10);
        let err = runner.run("Takıl").await.unwrap_err();
        assert!(err.contains("Döngü koruması"));
    }

    #[tokio::test]
    async fn max_steps_and_ask_user_and_cancel_during_wait() {
        let histories = Arc::new(Mutex::new(Vec::new()));
        let provider = Box::new(MockProvider::new(
            "gemini-2.5-flash-lite",
            true,
            VecDeque::from([
                LlmResponse {
                    text: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCall {
                        id: "1".into(),
                        name: "ask_user".into(),
                        arguments: json!({"question": "Mesaj gönderilsin mi?"}),
                        thought_signature: None,
                    }],
                    usage: TokenUsage::default(),
                },
                LlmResponse {
                    text: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCall {
                        id: "2".into(),
                        name: "finish".into(),
                        arguments: json!({"summary": "Onaylandı"}),
                        thought_signature: None,
                    }],
                    usage: TokenUsage::default(),
                },
            ]),
            Arc::clone(&histories),
        ));
        let device = Arc::new(MockDevice {
            ask_reply: Mutex::new("Evet".to_string()),
            ..Default::default()
        });
        let mut runner = AgentRunner::new(provider, device, Arc::new(MockStatus::default()), CancelHandle::new(), 5);
        assert_eq!(runner.run("Mesaj at").await.unwrap(), "Onaylandı");
        match &histories.lock().unwrap()[1][2] {
            Message::ToolResults(rs) => assert!(rs[0].output.contains("Evet")),
            _ => panic!("expected ask_user result"),
        }

        let cancel = CancelHandle::new();
        let cancel_trigger = cancel.clone();
        let wait_provider = Box::new(MockProvider::new(
            "deepseek-chat",
            false,
            VecDeque::from([LlmResponse {
                text: None,
                reasoning_content: None,
                tool_calls: vec![ToolCall {
                    id: "1".into(),
                    name: "wait_ms".into(),
                    arguments: json!({"ms": 5000}),
                    thought_signature: None,
                }],
                usage: TokenUsage::default(),
            }]),
            Arc::new(Mutex::new(Vec::new())),
        ));
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            cancel_trigger.cancel();
        });
        let start = std::time::Instant::now();
        let mut wait_runner = AgentRunner::new(wait_provider, Arc::new(MockDevice::default()), Arc::new(MockStatus::default()), cancel, 5);
        let err = wait_runner.run("Bekle").await.unwrap_err();
        assert!(err.contains("durduruldu"));
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn system_prompt_is_concise_and_enforces_finish_guard() {
        assert!(SYSTEM_PROMPT.len() < 400, "prompt too long: {} bytes", SYSTEM_PROMPT.len());
        assert!(SYSTEM_PROMPT.contains("open_app"));
        assert!(SYSTEM_PROMPT.contains("run_shell"));
        assert!(SYSTEM_PROMPT.contains("market://"));
        assert!(SYSTEM_PROMPT.contains("batch_actions"));
        assert!(SYSTEM_PROMPT.contains("finish"));
    }

    #[tokio::test]
    async fn compute_chess_move_tool_returns_mate_and_coordinates() {
        let histories = Arc::new(Mutex::new(Vec::new()));
        let provider = Box::new(MockProvider::new(
            "gemini-2.5-flash-lite",
            true,
            VecDeque::from([
                LlmResponse {
                    text: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCall {
                        id: "1".into(),
                        name: "compute_chess_move".into(),
                        arguments: json!({
                            "fen": "6k1/5ppp/8/8/8/8/5PPP/R5K1 w - - 0 1",
                            "bounds": "[0,200][800,1000]",
                            "black": false
                        }),
                        thought_signature: None,
                    }],
                    usage: TokenUsage::default(),
                },
                LlmResponse {
                    text: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCall {
                        id: "2".into(),
                        name: "finish".into(),
                        arguments: json!({"summary": "Mat hamlesi hesaplandı."}),
                        thought_signature: None,
                    }],
                    usage: TokenUsage::default(),
                },
            ]),
            Arc::clone(&histories),
        ));
        let mut runner = AgentRunner::with_local_engine(
            provider,
            Arc::new(MockDevice::default()),
            Arc::new(MockStatus::default()),
            CancelHandle::new(),
            5,
            LocalDecisionEngine::empty(),
        );
        let res = runner.run("Tahtayı çöz").await.unwrap();
        assert_eq!(res, "Mat hamlesi hesaplandı.");
        let hist2 = &histories.lock().unwrap()[1];
        match &hist2[2] {
            Message::ToolResults(rs) => {
                assert!(rs[0].output.contains("Ra8#"), "got: {}", rs[0].output);
                assert!(rs[0].output.contains("tap_from=(50,950)"), "got: {}", rs[0].output);
                assert!(rs[0].output.contains("tap_to=(50,250)"), "got: {}", rs[0].output);
            }
            _ => panic!("expected compute_chess_move tool result"),
        }
    }
}
