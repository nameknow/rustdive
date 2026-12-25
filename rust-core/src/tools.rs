use std::collections::BTreeMap;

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
    ComputeChessMove {
        fen: String,
        bounds: Option<String>,
        black_at_bottom: bool,
    },
    WebSearch { query: String },
    WebFetch { url: String },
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
            package_or_name: get_string(args, "package_or_name")
                .or_else(|_| get_string(args, "pkg"))?,
        }),
        "wait_ms" => Ok(BatchStep::WaitMs {
            ms: get_u64(args, "ms")?.min(5000),
        }),
        "run_shell" => Ok(BatchStep::RunShell {
            command: get_string(args, "command")
                .or_else(|_| get_string(args, "cmd"))?,
        }),
        "batch_actions" | "finish" | "ask_user" | "get_ui_tree" | "take_screenshot"
        | "compute_chess_move" | "web_search" | "web_fetch" => Err(format!(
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
            package_or_name: get_string(args, "package_or_name")
                .or_else(|_| get_string(args, "pkg"))?,
        }),
        "run_shell" => Ok(ActionCall::RunShell {
            command: get_string(args, "command")
                .or_else(|_| get_string(args, "cmd"))?,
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
            question: get_string(args, "question")
                .or_else(|_| get_string(args, "q"))?,
        }),
        "compute_chess_move" => Ok(ActionCall::ComputeChessMove {
            fen: get_string(args, "fen")?,
            bounds: args
                .get("bounds")
                .and_then(Value::as_str)
                .map(ToString::to_string),
            black_at_bottom: args
                .get("black")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }),
        "web_search" => Ok(ActionCall::WebSearch {
            query: get_string(args, "q")
                .or_else(|_| get_string(args, "query"))?,
        }),
        "web_fetch" => Ok(ActionCall::WebFetch {
            url: get_string(args, "url")?,
        }),
        "finish" => Ok(ActionCall::Finish {
            summary: get_string(args, "summary")
                .or_else(|_| get_string(args, "s"))?,
        }),
        other => Err(format!("Bilinmeyen araç: '{other}'.")),
    }
}

/// Recursively sorts JSON object keys using `BTreeMap` so serialized tool schemas are
/// byte-identical across calls regardless of map implementation or feature flags.
pub fn canonicalize_value(val: Value) -> Value {
    match val {
        Value::Object(map) => {
            let sorted: BTreeMap<String, Value> = map
                .into_iter()
                .map(|(k, v)| (k, canonicalize_value(v)))
                .collect();
            Value::Object(sorted.into_iter().collect())
        }
        Value::Array(arr) => Value::Array(arr.into_iter().map(canonicalize_value).collect()),
        other => other,
    }
}

/// Returns all 15 ultra-compact Gemini/OpenAI-compatible tool definitions
/// (>50% smaller total serialized JSON bytes vs v1's 4573 bytes) with deterministic key order.
pub fn all_tool_definitions() -> Vec<ToolDefinition> {
    let mut defs = vec![
        ToolDefinition {
            name: "get_ui_tree",
            description: "UI",
            parameters: json!({}),
        },
        ToolDefinition {
            name: "take_screenshot",
            description: "SS",
            parameters: json!({}),
        },
        ToolDefinition {
            name: "tap_id",
            description: "id",
            parameters: json!({
                "type": "object",
                "properties": {"id": {"type": "integer"}},
                "required": ["id"]
            }),
        },
        ToolDefinition {
            name: "tap_xy",
            description: "xy",
            parameters: json!({
                "type": "object",
                "properties": {"x": {"type": "integer"}, "y": {"type": "integer"}},
                "required": ["x", "y"]
            }),
        },
        ToolDefinition {
            name: "long_press",
            description: "LP",
            parameters: json!({
                "type": "object",
                "properties": {"x": {"type": "integer"}, "y": {"type": "integer"}},
                "required": ["x", "y"]
            }),
        },
        ToolDefinition {
            name: "swipe",
            description: "Sw",
            parameters: json!({
                "type": "object",
                "properties": {
                    "x1": {"type": "integer"},
                    "y1": {"type": "integer"},
                    "x2": {"type": "integer"},
                    "y2": {"type": "integer"}
                },
                "required": ["x1", "y1", "x2", "y2"]
            }),
        },
        ToolDefinition {
            name: "type_text",
            description: "Tx",
            parameters: json!({
                "type": "object",
                "properties": {"text": {"type": "string"}},
                "required": ["text"]
            }),
        },
        ToolDefinition {
            name: "press_key",
            description: "HOME/BACK/ENTER",
            parameters: json!({
                "type": "object",
                "properties": {"key": {"type": "string"}},
                "required": ["key"]
            }),
        },
        ToolDefinition {
            name: "open_app",
            description: "App",
            parameters: json!({
                "type": "object",
                "properties": {"pkg": {"type": "string"}},
                "required": ["pkg"]
            }),
        },
        ToolDefinition {
            name: "run_shell",
            description: "Sh",
            parameters: json!({
                "type": "object",
                "properties": {"cmd": {"type": "string"}},
                "required": ["cmd"]
            }),
        },
        ToolDefinition {
            name: "batch_actions",
            description: "Batch",
            parameters: json!({
                "type": "object",
                "properties": {
                    "actions": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "action": {"type": "string"},
                                "id": {"type": "integer"},
                                "x": {"type": "integer"},
                                "y": {"type": "integer"},
                                "ms": {"type": "integer"},
                                "text": {"type": "string"},
                                "key": {"type": "string"},
                                "pkg": {"type": "string"},
                                "cmd": {"type": "string"}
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
            description: "W",
            parameters: json!({
                "type": "object",
                "properties": {"ms": {"type": "integer"}},
                "required": ["ms"]
            }),
        },
        ToolDefinition {
            name: "ask_user",
            description: "Ask",
            parameters: json!({
                "type": "object",
                "properties": {"q": {"type": "string"}},
                "required": ["q"]
            }),
        },
        ToolDefinition {
            name: "compute_chess_move",
            description: "FEN",
            parameters: json!({
                "type": "object",
                "properties": {
                    "fen": {"type": "string"},
                    "bounds": {"type": "string"},
                    "black": {"type": "boolean"}
                },
                "required": ["fen"]
            }),
        },
        ToolDefinition {
            name: "web_search",
            description: "Web",
            parameters: json!({
                "type": "object",
                "properties": {"q": {"type": "string"}},
                "required": ["q"]
            }),
        },
        ToolDefinition {
            name: "web_fetch",
            description: "URL",
            parameters: json!({
                "type": "object",
                "properties": {"url": {"type": "string"}},
                "required": ["url"]
            }),
        },
        ToolDefinition {
            name: "finish",
            description: "End",
            parameters: json!({
                "type": "object",
                "properties": {"s": {"type": "string"}},
                "required": ["s"]
            }),
        },
    ];
    for def in &mut defs {
        let taken = std::mem::take(&mut def.parameters);
        def.parameters = canonicalize_value(taken);
    }
    defs
}

#[cfg(test)]
mod tests {
    use super::*;

    const V1_TOOL_SCHEMA_BYTES: usize = 4573;

    #[test]
    fn defines_all_17_gemini_compatible_and_compact_tools() {
        let defs = all_tool_definitions();
        assert_eq!(defs.len(), 17);
        let serialized = serde_json::to_string(&defs).unwrap();
        assert!(!serialized.contains("additionalProperties"));
        // Verify original 15-tool subset stays >=50% smaller than v1 (4573 bytes -> <=2286 bytes)
        // and all 17 tools combined stay tightly bounded.
        let core_15: Vec<&ToolDefinition> = defs
            .iter()
            .filter(|d| !matches!(d.name, "web_search" | "web_fetch"))
            .collect();
        let core_15_len = serde_json::to_string(&core_15).unwrap().len();
        assert!(
            core_15_len * 2 <= V1_TOOL_SCHEMA_BYTES,
            "15-tool core subset must be >=50% smaller than v1 ({} bytes), got {} bytes",
            V1_TOOL_SCHEMA_BYTES,
            core_15_len
        );
        assert!(
            serialized.len() <= 2550,
            "17-tool schemas must stay compact (<=2550 bytes), got {} bytes",
            serialized.len()
        );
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
            "compute_chess_move",
            "web_search",
            "web_fetch",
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

    #[test]
    fn tool_schemas_and_provider_prefixes_are_byte_deterministic() {
        let first = serde_json::to_string(&all_tool_definitions()).unwrap();
        let second = serde_json::to_string(&all_tool_definitions()).unwrap();
        assert_eq!(first, second);

        let msg = [crate::providers::Message::UserText("test".to_string())];
        let g1 = serde_json::to_string(&crate::providers::gemini::GeminiProvider::build_request_body(
            "sys",
            &msg,
            &all_tool_definitions(),
        ))
        .unwrap();
        let g2 = serde_json::to_string(&crate::providers::gemini::GeminiProvider::build_request_body(
            "sys",
            &msg,
            &all_tool_definitions(),
        ))
        .unwrap();
        assert_eq!(g1, g2);

        let d1 = serde_json::to_string(&crate::providers::deepseek::DeepSeekProvider::build_request_body(
            "deepseek-chat",
            "sys",
            &msg,
            &all_tool_definitions(),
        ))
        .unwrap();
        let d2 = serde_json::to_string(&crate::providers::deepseek::DeepSeekProvider::build_request_body(
            "deepseek-chat",
            "sys",
            &msg,
            &all_tool_definitions(),
        ))
        .unwrap();
        assert_eq!(d1, d2);
    }
}
