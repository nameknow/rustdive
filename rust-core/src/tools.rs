use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDefinition {
    pub name: &'static str,
    pub description: &'static str,
    pub parameters: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BatchStep {
    TapId { id: u32 },
    TapXy { x: i32, y: i32 },
    LongPress { x: i32, y: i32, ms: u32 },
    Swipe { x1: i32, y1: i32, x2: i32, y2: i32, ms: u32 },
    TypeText { text: String },
    PressKey { key: String },
    OpenApp { package_or_name: String },
    WaitMs { ms: u64 },
    RunShell { command: String },
}

#[derive(Debug, Clone, PartialEq)]
pub enum ActionCall {
    GetUiTree,
    TakeScreenshot,
    TapId { id: u32 },
    TapXy { x: i32, y: i32 },
    LongPress { x: i32, y: i32, ms: u32 },
    Swipe { x1: i32, y1: i32, x2: i32, y2: i32, ms: u32 },
    TypeText { text: String },
    PressKey { key: String },
    OpenApp { package_or_name: String },
    RunShell { command: String },
    BatchActions { actions: Vec<BatchStep> },
    WaitMs { ms: u64 },
    AskUser { question: String },
    Finish { summary: String },
}

pub fn map_key_to_keycode(key: &str) -> Result<i32, String> {
    match key.trim().to_ascii_uppercase().as_str() {
        "HOME" => Ok(3),
        "BACK" => Ok(4),
        "ENTER" => Ok(66),
        "DEL" | "DELETE" | "BACKSPACE" => Ok(67),
        "RECENTS" | "APP_SWITCH" => Ok(187),
        "TAB" => Ok(61),
        "ESCAPE" | "ESC" => Ok(111),
        "VOLUME_UP" => Ok(24),
        "VOLUME_DOWN" => Ok(25),
        "POWER" => Ok(26),
        "PASTE" => Ok(279),
        other => Err(format!(
            "Desteklenmeyen tuş: '{other}'. Desteklenenler: HOME, BACK, ENTER, DEL, RECENTS, TAB, ESCAPE, VOLUME_UP, VOLUME_DOWN, POWER, PASTE."
        )),
    }
}

fn get_i32(args: &Value, key: &str) -> Result<i32, String> {
    let val = args
        .get(key)
        .ok_or_else(|| format!("Eksik parametre: '{key}'"))?;
    val.as_i64()
        .or_else(|| val.as_f64().map(|f| f.round() as i64))
        .and_then(|n| i32::try_from(n).ok())
        .ok_or_else(|| format!("Geçersiz tamsayı parametre: '{key}'"))
}

fn get_u32(args: &Value, key: &str, default_val: Option<u32>) -> Result<u32, String> {
    match args.get(key) {
        Some(v) => v
            .as_u64()
            .or_else(|| v.as_i64().filter(|&n| n >= 0).map(|n| n as u64))
            .or_else(|| v.as_f64().filter(|&f| f >= 0.0).map(|f| f.round() as u64))
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| format!("Geçersiz pozitif tamsayı parametre: '{key}'")),
        None => default_val.ok_or_else(|| format!("Eksik parametre: '{key}'")),
    }
}

fn get_u64(args: &Value, key: &str) -> Result<u64, String> {
    let val = args
        .get(key)
        .ok_or_else(|| format!("Eksik parametre: '{key}'"))?;
    val.as_u64()
        .or_else(|| val.as_i64().filter(|&n| n >= 0).map(|n| n as u64))
        .or_else(|| val.as_f64().filter(|&f| f >= 0.0).map(|f| f.round() as u64))
        .ok_or_else(|| format!("Geçersiz milisaniye değeri: '{key}'"))
}

fn get_string(args: &Value, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .ok_or_else(|| format!("Eksik metin parametre: '{key}'"))
}

pub fn parse_batch_step(item: &Value) -> Result<BatchStep, String> {
    let action_name = item
        .get("action")
        .or_else(|| item.get("name"))
        .or_else(|| item.get("tool"))
        .and_then(Value::as_str)
        .ok_or_else(|| "batch_actions öğesinde 'action' alanı eksik.".to_string())?;

    let args = item.get("args").unwrap_or(item);

    match action_name {
        "tap_id" => Ok(BatchStep::TapId {
            id: get_u32(args, "id", None)?,
        }),
        "tap_xy" => Ok(BatchStep::TapXy {
            x: get_i32(args, "x")?,
            y: get_i32(args, "y")?,
        }),
        "long_press" => Ok(BatchStep::LongPress {
            x: get_i32(args, "x")?,
            y: get_i32(args, "y")?,
            ms: get_u32(args, "ms", Some(800))?,
        }),
        "swipe" => Ok(BatchStep::Swipe {
            x1: get_i32(args, "x1")?,
            y1: get_i32(args, "y1")?,
            x2: get_i32(args, "x2")?,
            y2: get_i32(args, "y2")?,
            ms: get_u32(args, "ms", Some(300))?,
        }),
        "type_text" => Ok(BatchStep::TypeText {
            text: get_string(args, "text")?,
        }),
        "press_key" => {
            let key = get_string(args, "key")?;
            let _ = map_key_to_keycode(&key)?;
            Ok(BatchStep::PressKey { key })
        }
        "open_app" => Ok(BatchStep::OpenApp {
            package_or_name: get_string(args, "package_or_name")?,
        }),
        "wait_ms" => Ok(BatchStep::WaitMs {
            ms: get_u64(args, "ms")?.min(5000),
        }),
        "run_shell" => Ok(BatchStep::RunShell {
            command: get_string(args, "command")?,
        }),
        "batch_actions" | "finish" | "ask_user" | "get_ui_tree" | "take_screenshot" => Err(format!(
            "'{action_name}' aracı batch_actions içinde kullanılamaz."
        )),
        other => Err(format!("Bilinmeyen batch_actions adımı: '{other}'.")),
    }
}

pub fn parse_action_call(name: &str, args: &Value) -> Result<ActionCall, String> {
    match name {
        "get_ui_tree" => Ok(ActionCall::GetUiTree),
        "take_screenshot" => Ok(ActionCall::TakeScreenshot),
        "tap_id" => Ok(ActionCall::TapId {
            id: get_u32(args, "id", None)?,
        }),
        "tap_xy" => Ok(ActionCall::TapXy {
            x: get_i32(args, "x")?,
            y: get_i32(args, "y")?,
        }),
        "long_press" => Ok(ActionCall::LongPress {
            x: get_i32(args, "x")?,
            y: get_i32(args, "y")?,
            ms: get_u32(args, "ms", Some(800))?,
        }),
        "swipe" => Ok(ActionCall::Swipe {
            x1: get_i32(args, "x1")?,
            y1: get_i32(args, "y1")?,
            x2: get_i32(args, "x2")?,
            y2: get_i32(args, "y2")?,
            ms: get_u32(args, "ms", Some(300))?,
        }),
        "type_text" => Ok(ActionCall::TypeText {
            text: get_string(args, "text")?,
        }),
        "press_key" => {
            let key = get_string(args, "key")?;
            let _ = map_key_to_keycode(&key)?;
            Ok(ActionCall::PressKey { key })
        }
        "open_app" => Ok(ActionCall::OpenApp {
            package_or_name: get_string(args, "package_or_name")?,
        }),
        "run_shell" => Ok(ActionCall::RunShell {
            command: get_string(args, "command")?,
        }),
        "batch_actions" => {
            let arr = args
                .get("actions")
                .and_then(Value::as_array)
                .ok_or_else(|| "batch_actions için 'actions' dizisi gerekli.".to_string())?;
            if arr.is_empty() {
                return Err("batch_actions 'actions' dizisi boş olamaz.".to_string());
            }
            let mut steps = Vec::with_capacity(arr.len());
            for item in arr {
                steps.push(parse_batch_step(item)?);
            }
            Ok(ActionCall::BatchActions { actions: steps })
        }
        "wait_ms" => Ok(ActionCall::WaitMs {
            ms: get_u64(args, "ms")?.min(5000),
        }),
        "ask_user" => Ok(ActionCall::AskUser {
            question: get_string(args, "question")?,
        }),
        "finish" => Ok(ActionCall::Finish {
            summary: get_string(args, "summary")?,
        }),
        other => Err(format!("Bilinmeyen araç: '{other}'.")),
    }
}

/// Returns all 14 tool definitions using Gemini-compatible JSON schemas
/// (no `additionalProperties` or unsupported keywords).
pub fn all_tool_definitions() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition {
            name: "get_ui_tree",
            description: "Mevcut ekrandaki etkileşimli öğeleri kısa [id] listesi olarak okur. İlk turda gerekmiyorsa çağırma.",
            parameters: json!({
                "type": "object",
                "properties": {}
            }),
        },
        ToolDefinition {
            name: "take_screenshot",
            description: "Yalnızca UI ağacı yetersizse (ikon, görsel, harita, canvas) ve aktif model vision destekliyorsa ekran görüntüsü alır (max 720px JPEG).",
            parameters: json!({
                "type": "object",
                "properties": {}
            }),
        },
        ToolDefinition {
            name: "tap_id",
            description: "Son get_ui_tree çıktısındaki [id] öğesinin merkezine dokunur.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "id": { "type": "integer", "description": "get_ui_tree çıktısındaki öğe ID numarası" }
                },
                "required": ["id"]
            }),
        },
        ToolDefinition {
            name: "tap_xy",
            description: "Ham piksel koordinatına dokunur (genellikle screenshot sonrası).",
            parameters: json!({
                "type": "object",
                "properties": {
                    "x": { "type": "integer", "description": "X koordinatı" },
                    "y": { "type": "integer", "description": "Y koordinatı" }
                },
                "required": ["x", "y"]
            }),
        },
        ToolDefinition {
            name: "long_press",
            description: "Belirtilen koordinata uzun basar.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "x": { "type": "integer", "description": "X koordinatı" },
                    "y": { "type": "integer", "description": "Y koordinatı" },
                    "ms": { "type": "integer", "description": "Basılı tutma süresi (ms, varsayılan 800)" }
                },
                "required": ["x", "y"]
            }),
        },
        ToolDefinition {
            name: "swipe",
            description: "Başlangıç koordinatından bitiş koordinatına kaydırır.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "x1": { "type": "integer", "description": "Başlangıç X" },
                    "y1": { "type": "integer", "description": "Başlangıç Y" },
                    "x2": { "type": "integer", "description": "Bitiş X" },
                    "y2": { "type": "integer", "description": "Bitiş Y" },
                    "ms": { "type": "integer", "description": "Kaydırma süresi (ms, varsayılan 300)" }
                },
                "required": ["x1", "y1", "x2", "y2"]
            }),
        },
        ToolDefinition {
            name: "type_text",
            description: "Odaklı metin alanına metin yazar (Türkçe karakterleri destekler).",
            parameters: json!({
                "type": "object",
                "properties": {
                    "text": { "type": "string", "description": "Yazılacak metin" }
                },
                "required": ["text"]
            }),
        },
        ToolDefinition {
            name: "press_key",
            description: "Sistem tuşuna basar: HOME, BACK, ENTER, DEL, RECENTS, TAB, ESCAPE, VOLUME_UP, VOLUME_DOWN, POWER, PASTE.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "key": {
                        "type": "string",
                        "enum": ["HOME", "BACK", "ENTER", "DEL", "RECENTS", "TAB", "ESCAPE", "VOLUME_UP", "VOLUME_DOWN", "POWER", "PASTE"],
                        "description": "Basılacak tuş adı"
                    }
                },
                "required": ["key"]
            }),
        },
        ToolDefinition {
            name: "open_app",
            description: "Uygulamayı paket adı veya görünen adıyla doğrudan açar.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "package_or_name": { "type": "string", "description": "Paket adı (örn. com.android.settings) veya uygulama adı" }
                },
                "required": ["package_or_name"]
            }),
        },
        ToolDefinition {
            name: "run_shell",
            description: "Shizuku shell yetkisiyle doğrudan kabuk komutu çalıştırır (ayar, intent, paket listesi vb.).",
            parameters: json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Çalıştırılacak shell komutu" }
                },
                "required": ["command"]
            }),
        },
        ToolDefinition {
            name: "batch_actions",
            description: "Ardışık kesin adımları tek turda sırayla çalıştırır (tap_id, tap_xy, long_press, swipe, type_text, press_key, open_app, wait_ms, run_shell).",
            parameters: json!({
                "type": "object",
                "properties": {
                    "actions": {
                        "type": "array",
                        "description": "Sırayla çalıştırılacak aksiyon listesi",
                        "items": {
                            "type": "object",
                            "properties": {
                                "action": {
                                    "type": "string",
                                    "enum": ["tap_id", "tap_xy", "long_press", "swipe", "type_text", "press_key", "open_app", "wait_ms", "run_shell"]
                                },
                                "id": { "type": "integer" },
                                "x": { "type": "integer" },
                                "y": { "type": "integer" },
                                "x1": { "type": "integer" },
                                "y1": { "type": "integer" },
                                "x2": { "type": "integer" },
                                "y2": { "type": "integer" },
                                "ms": { "type": "integer" },
                                "text": { "type": "string" },
                                "key": { "type": "string" },
                                "package_or_name": { "type": "string" },
                                "command": { "type": "string" }
                            },
                            "required": ["action"]
                        }
                    }
                },
                "required": ["actions"]
            }),
        },
        ToolDefinition {
            name: "wait_ms",
            description: "Ekran yüklenmesi için bekler (en fazla 5000 ms).",
            parameters: json!({
                "type": "object",
                "properties": {
                    "ms": { "type": "integer", "description": "Bekleme süresi (ms, max 5000)" }
                },
                "required": ["ms"]
            }),
        },
        ToolDefinition {
            name: "ask_user",
            description: "Ödeme, silme, mesaj gönderme gibi kritik onaylar veya belirsizlikler için kullanıcıya yüzen çubukta soru sorar.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "question": { "type": "string", "description": "Kullanıcıya sorulacak kısa net soru" }
                },
                "required": ["question"]
            }),
        },
        ToolDefinition {
            name: "finish",
            description: "Görev tamamlandığında kısa tek satırlık özetle işlemi sonlandırır.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "summary": { "type": "string", "description": "Kullanıcıya gösterilecek kısa sonuç özeti" }
                },
                "required": ["summary"]
            }),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defines_all_14_gemini_compatible_tools() {
        let defs = all_tool_definitions();
        assert_eq!(defs.len(), 14);
        let serialized = serde_json::to_string(&defs).unwrap();
        assert!(!serialized.contains("additionalProperties"));
        let names: Vec<&str> = defs.iter().map(|d| d.name).collect();
        for expected in [
            "get_ui_tree",
            "take_screenshot",
            "tap_id",
            "tap_xy",
            "long_press",
            "swipe",
            "type_text",
            "press_key",
            "open_app",
            "run_shell",
            "batch_actions",
            "wait_ms",
            "ask_user",
            "finish",
        ] {
            assert!(names.contains(&expected), "missing tool {expected}");
        }
    }

    #[test]
    fn batch_actions_parses_valid_and_rejects_forbidden_nested_tools() {
        let valid = json!({
            "actions": [
                { "action": "tap_id", "id": 1 },
                { "action": "type_text", "text": "hava durumu" },
                { "action": "press_key", "key": "ENTER" },
                { "action": "wait_ms", "ms": 9999 }
            ]
        });
        let parsed = parse_action_call("batch_actions", &valid).unwrap();
        assert_eq!(
            parsed,
            ActionCall::BatchActions {
                actions: vec![
                    BatchStep::TapId { id: 1 },
                    BatchStep::TypeText { text: "hava durumu".to_string() },
                    BatchStep::PressKey { key: "ENTER".to_string() },
                    BatchStep::WaitMs { ms: 5000 },
                ]
            }
        );

        for forbidden in ["batch_actions", "finish", "ask_user", "get_ui_tree", "take_screenshot"] {
            let bad = json!({ "actions": [{ "action": forbidden }] });
            assert!(
                parse_action_call("batch_actions", &bad).is_err(),
                "{forbidden} must be rejected inside batch_actions"
            );
        }
    }

    #[test]
    fn keycode_mapping_works() {
        assert_eq!(map_key_to_keycode("home").unwrap(), 3);
        assert_eq!(map_key_to_keycode("BACK").unwrap(), 4);
        assert_eq!(map_key_to_keycode("ENTER").unwrap(), 66);
        assert_eq!(map_key_to_keycode("DEL").unwrap(), 67);
        assert_eq!(map_key_to_keycode("RECENTS").unwrap(), 187);
        assert_eq!(map_key_to_keycode("PASTE").unwrap(), 279);
        assert!(map_key_to_keycode("UNKNOWN_KEY").is_err());
    }
}
