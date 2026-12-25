pub mod agent;
pub mod bridge;
pub mod config;
pub mod engines;
pub mod local_engine;
pub mod loop_detector;
pub mod providers;
pub mod skills;
pub mod tools;
pub mod web_tools;
pub mod xml_pruner;

use std::sync::{Arc, Mutex, OnceLock};

use jni::objects::{GlobalRef, JByteArray, JClass, JObject, JString, JValue};
use jni::sys::jstring;
use jni::{JNIEnv, JavaVM};
use serde_json::json;
use tokio::runtime::Runtime;

use crate::agent::AgentRunner;
use crate::bridge::{CancelHandle, DeviceExecutor, RunMetrics, StatusCallback};
use crate::config::ProviderConfig;
use crate::local_engine::LocalDecisionEngine;
use crate::providers::build_provider;
use crate::xml_pruner::prune_xml;

static RUNTIME: OnceLock<Runtime> = OnceLock::new();
static ACTIVE_CANCEL: OnceLock<Mutex<Option<CancelHandle>>> = OnceLock::new();

fn runtime() -> &'static Runtime {
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("tokio runtime creation failed")
    })
}

fn active_cancel_slot() -> &'static Mutex<Option<CancelHandle>> {
    ACTIVE_CANCEL.get_or_init(|| Mutex::new(None))
}

fn take_java_exception(env: &mut JNIEnv<'_>) -> Option<String> {
    match env.exception_check() {
        Ok(true) => {
            let msg = env
                .exception_occurred()
                .ok()
                .and_then(|exc| {
                    let _ = env.exception_clear();
                    env.call_method(exc, "toString", "()Ljava/lang/String;", &[])
                        .ok()
                        .and_then(|v| v.l().ok())
                        .and_then(|obj| {
                            let jstr = JString::from(obj);
                            env.get_string(&jstr).ok().map(|s| s.into())
                        })
                })
                .unwrap_or_else(|| "JVM exception".to_string());
            let _ = env.exception_clear();
            Some(msg)
        }
        _ => None,
    }
}

struct JniErr(String);

impl From<jni::errors::Error> for JniErr {
    fn from(e: jni::errors::Error) -> Self {
        Self(format!("JNI hatası: {e}"))
    }
}

struct JniDeviceExecutor {
    jvm: JavaVM,
    obj: GlobalRef,
}

impl JniDeviceExecutor {
    fn call_string(
        &self,
        method: &str,
        sig: &str,
        build_args: impl for<'a, 'local> FnOnce(
            &'a mut JNIEnv<'local>,
        ) -> Result<Vec<jni::objects::JValueOwned<'local>>, JniErr>,
    ) -> Result<String, String> {
        let mut env = self
            .jvm
            .attach_current_thread()
            .map_err(|e| format!("JNI attach hatası: {e}"))?;

        env.with_local_frame(32, |env| -> Result<String, JniErr> {
            let args_owned = build_args(env)?;
            let borrowed: Vec<JValue<'_, '_>> = args_owned.iter().map(|v| v.borrow()).collect();
            let res = env.call_method(self.obj.as_obj(), method, sig, &borrowed);
            if let Some(ex) = take_java_exception(env) {
                return Err(JniErr(format!("{method} JVM hatası: {ex}")));
            }
            let obj = res
                .map_err(|e| JniErr(format!("{method} JNI çağrı hatası: {e}")))?
                .l()
                .map_err(|e| JniErr(format!("{method} dönüş tipi hatası: {e}")))?;
            if obj.is_null() {
                return Ok(String::new());
            }
            let jstr = JString::from(obj);
            let out: String = env
                .get_string(&jstr)
                .map_err(|e| JniErr(format!("{method} string dönüşüm hatası: {e}")))?
                .into();
            Ok(out)
        })
        .map_err(|e| e.0)
    }
}

impl DeviceExecutor for JniDeviceExecutor {
    fn get_foreground_app(&self) -> Result<String, String> {
        self.call_string("getForegroundApp", "()Ljava/lang/String;", |_| Ok(vec![]))
    }

    fn dump_ui_xml(&self) -> Result<String, String> {
        self.call_string("dumpUiXml", "()Ljava/lang/String;", |_| Ok(vec![]))
    }

    fn take_screenshot_png(&self) -> Result<Vec<u8>, String> {
        let mut env = self
            .jvm
            .attach_current_thread()
            .map_err(|e| format!("JNI attach hatası: {e}"))?;

        env.with_local_frame(16, |env| -> Result<Vec<u8>, JniErr> {
            let res = env.call_method(self.obj.as_obj(), "takeScreenshotPng", "()[B", &[]);
            if let Some(ex) = take_java_exception(env) {
                return Err(JniErr(format!("takeScreenshotPng JVM hatası: {ex}")));
            }
            let obj = res
                .map_err(|e| JniErr(format!("takeScreenshotPng çağrı hatası: {e}")))?
                .l()
                .map_err(|e| JniErr(format!("takeScreenshotPng dönüş hatası: {e}")))?;
            if obj.is_null() {
                return Err(JniErr("Ekran görüntüsü boş döndü.".to_string()));
            }
            let byte_arr = JByteArray::from(obj);
            env.convert_byte_array(byte_arr)
                .map_err(|e| JniErr(format!("ByteArray okuma hatası: {e}")))
        })
        .map_err(|e| e.0)
    }

    fn tap(&self, x: i32, y: i32) -> Result<String, String> {
        self.call_string("tap", "(II)Ljava/lang/String;", |_| {
            Ok(vec![
                jni::objects::JValueOwned::Int(x),
                jni::objects::JValueOwned::Int(y),
            ])
        })
    }

    fn long_press(&self, x: i32, y: i32, ms: u32) -> Result<String, String> {
        self.call_string("longPress", "(III)Ljava/lang/String;", |_| {
            Ok(vec![
                jni::objects::JValueOwned::Int(x),
                jni::objects::JValueOwned::Int(y),
                jni::objects::JValueOwned::Int(ms as i32),
            ])
        })
    }

    fn swipe(&self, x1: i32, y1: i32, x2: i32, y2: i32, ms: u32) -> Result<String, String> {
        self.call_string("swipe", "(IIIII)Ljava/lang/String;", |_| {
            Ok(vec![
                jni::objects::JValueOwned::Int(x1),
                jni::objects::JValueOwned::Int(y1),
                jni::objects::JValueOwned::Int(x2),
                jni::objects::JValueOwned::Int(y2),
                jni::objects::JValueOwned::Int(ms as i32),
            ])
        })
    }

    fn type_text(&self, text: &str) -> Result<String, String> {
        let text = text.to_string();
        self.call_string("typeText", "(Ljava/lang/String;)Ljava/lang/String;", |env| {
            let s = env
                .new_string(&text)
                .map_err(|e| JniErr(format!("JString oluşturma hatası: {e}")))?;
            Ok(vec![jni::objects::JValueOwned::Object(JObject::from(s))])
        })
    }

    fn press_key(&self, keycode: i32) -> Result<String, String> {
        self.call_string("pressKey", "(I)Ljava/lang/String;", |_| {
            Ok(vec![jni::objects::JValueOwned::Int(keycode)])
        })
    }

    fn open_app(&self, package_or_name: &str) -> Result<String, String> {
        let pkg = package_or_name.to_string();
        self.call_string("openApp", "(Ljava/lang/String;)Ljava/lang/String;", |env| {
            let s = env
                .new_string(&pkg)
                .map_err(|e| JniErr(format!("JString oluşturma hatası: {e}")))?;
            Ok(vec![jni::objects::JValueOwned::Object(JObject::from(s))])
        })
    }

    fn run_shell(&self, command: &str) -> Result<String, String> {
        let cmd = command.to_string();
        self.call_string("runShell", "(Ljava/lang/String;)Ljava/lang/String;", |env| {
            let s = env
                .new_string(&cmd)
                .map_err(|e| JniErr(format!("JString oluşturma hatası: {e}")))?;
            Ok(vec![jni::objects::JValueOwned::Object(JObject::from(s))])
        })
    }

    fn ask_user(&self, question: &str) -> Result<String, String> {
        let q = question.to_string();
        self.call_string("askUser", "(Ljava/lang/String;)Ljava/lang/String;", |env| {
            let s = env
                .new_string(&q)
                .map_err(|e| JniErr(format!("JString oluşturma hatası: {e}")))?;
            Ok(vec![jni::objects::JValueOwned::Object(JObject::from(s))])
        })
    }
}

struct JniStatusCallback {
    jvm: JavaVM,
    obj: GlobalRef,
}

impl StatusCallback for JniStatusCallback {
    fn on_status(&self, step: u32, phase: &str, message: &str) {
        if let Ok(mut env) = self.jvm.attach_current_thread() {
            let _ = env.with_local_frame(16, |env| -> Result<(), JniErr> {
                let phase_s = env.new_string(phase)?;
                let msg_s = env.new_string(message)?;
                let _ = env.call_method(
                    self.obj.as_obj(),
                    "onStatus",
                    "(ILjava/lang/String;Ljava/lang/String;)V",
                    &[
                        JValue::Int(step as i32),
                        JValue::Object(&phase_s),
                        JValue::Object(&msg_s),
                    ],
                );
                let _ = take_java_exception(env);
                Ok(())
            });
        }
    }

    fn on_usage(&self, metrics: RunMetrics) {
        if let Ok(mut env) = self.jvm.attach_current_thread() {
            let _ = env.with_local_frame(16, |env| -> Result<(), JniErr> {
                let badge_s = env.new_string(metrics.format_badge())?;
                let _ = env.call_method(
                    self.obj.as_obj(),
                    "onUsage",
                    "(IJJZLjava/lang/String;)V",
                    &[
                        JValue::Int(metrics.api_requests as i32),
                        JValue::Long(metrics.input_tokens as i64),
                        JValue::Long(metrics.output_tokens as i64),
                        JValue::Bool(if metrics.handled_locally { 1 } else { 0 }),
                        JValue::Object(&badge_s),
                    ],
                );
                let _ = take_java_exception(env);
                Ok(())
            });
        }
    }

    fn on_finished(&self, summary: &str) {
        if let Ok(mut env) = self.jvm.attach_current_thread() {
            let _ = env.with_local_frame(16, |env| -> Result<(), JniErr> {
                let s = env.new_string(summary)?;
                let _ = env.call_method(
                    self.obj.as_obj(),
                    "onFinished",
                    "(Ljava/lang/String;)V",
                    &[JValue::Object(&s)],
                );
                let _ = take_java_exception(env);
                Ok(())
            });
        }
    }

    fn on_error(&self, error: &str) {
        if let Ok(mut env) = self.jvm.attach_current_thread() {
            let _ = env.with_local_frame(16, |env| -> Result<(), JniErr> {
                let s = env.new_string(error)?;
                let _ = env.call_method(
                    self.obj.as_obj(),
                    "onError",
                    "(Ljava/lang/String;)V",
                    &[JValue::Object(&s)],
                );
                let _ = take_java_exception(env);
                Ok(())
            });
        }
    }
}

fn to_jstring(env: &mut JNIEnv<'_>, s: &str) -> jstring {
    env.new_string(s)
        .map(JString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_rustdive_app_RustBridge_nativeVersion(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jstring {
    to_jstring(&mut env, env!("CARGO_PKG_VERSION"))
}

#[no_mangle]
pub extern "system" fn Java_com_rustdive_app_RustBridge_nativePruneXml(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    raw_xml: JString<'_>,
) -> jstring {
    let xml: String = match env.get_string(&raw_xml) {
        Ok(s) => s.into(),
        Err(e) => {
            let out = json!({ "ok": false, "error": format!("XML okunamadı: {e}") }).to_string();
            return to_jstring(&mut env, &out);
        }
    };

    let out = match prune_xml(&xml) {
        Ok(pruned) => json!({
            "ok": true,
            "count": pruned.element_count,
            "text": pruned.text
        })
        .to_string(),
        Err(e) => json!({ "ok": false, "error": e }).to_string(),
    };
    to_jstring(&mut env, &out)
}

#[no_mangle]
pub extern "system" fn Java_com_rustdive_app_RustBridge_nativeCancelAgent(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) {
    if let Ok(guard) = active_cancel_slot().lock() {
        if let Some(handle) = guard.as_ref() {
            handle.cancel();
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_rustdive_app_RustBridge_nativeRunAgent(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    config_json: JString<'_>,
    command: JString<'_>,
    executor_obj: JObject<'_>,
    callback_obj: JObject<'_>,
) -> jstring {
    let cfg_str: String = match env.get_string(&config_json) {
        Ok(s) => s.into(),
        Err(e) => {
            let out = json!({ "ok": false, "error": format!("Config JSON okunamadı: {e}") }).to_string();
            return to_jstring(&mut env, &out);
        }
    };

    let cmd_str: String = match env.get_string(&command) {
        Ok(s) => s.into(),
        Err(e) => {
            let out = json!({ "ok": false, "error": format!("Komut okunamadı: {e}") }).to_string();
            return to_jstring(&mut env, &out);
        }
    };

    let cfg: ProviderConfig = match serde_json::from_str(&cfg_str) {
        Ok(c) => c,
        Err(e) => {
            let out = json!({ "ok": false, "error": format!("Config ayrıştırma hatası: {e}") }).to_string();
            return to_jstring(&mut env, &out);
        }
    };

    let provider = match build_provider(&cfg) {
        Ok(p) => p,
        Err(e) => {
            let out = json!({ "ok": false, "error": e.to_string() }).to_string();
            return to_jstring(&mut env, &out);
        }
    };

    let jvm = match env.get_java_vm() {
        Ok(vm) => vm,
        Err(e) => {
            let out = json!({ "ok": false, "error": format!("JavaVM alınamadı: {e}") }).to_string();
            return to_jstring(&mut env, &out);
        }
    };

    let exec_ref = match env.new_global_ref(executor_obj) {
        Ok(r) => r,
        Err(e) => {
            let out = json!({ "ok": false, "error": format!("Executor ref hatası: {e}") }).to_string();
            return to_jstring(&mut env, &out);
        }
    };

    let cb_ref = match env.new_global_ref(callback_obj) {
        Ok(r) => r,
        Err(e) => {
            let out = json!({ "ok": false, "error": format!("Callback ref hatası: {e}") }).to_string();
            return to_jstring(&mut env, &out);
        }
    };

    let jvm_cb = match env.get_java_vm() {
        Ok(vm) => vm,
        Err(e) => {
            let out = json!({ "ok": false, "error": format!("JavaVM (cb) alınamadı: {e}") }).to_string();
            return to_jstring(&mut env, &out);
        }
    };

    let executor = Arc::new(JniDeviceExecutor { jvm, obj: exec_ref });
    let callback = Arc::new(JniStatusCallback {
        jvm: jvm_cb,
        obj: cb_ref,
    });

    let cancel = CancelHandle::new();
    if let Ok(mut guard) = active_cancel_slot().lock() {
        if let Some(prev) = guard.take() {
            prev.cancel();
        }
        *guard = Some(cancel.clone());
    }

    let max_steps = cfg.normalized_max_steps();
    let installed_apps = cfg.installed_apps.clone();
    let stockfish_path = cfg.stockfish_path.clone();
    let data_dir = cfg.data_dir.clone();
    let (result, metrics) = runtime().block_on(async move {
        let engine = LocalDecisionEngine::with_runtime_paths(
            installed_apps,
            stockfish_path,
            data_dir,
        );
        let mut runner =
            AgentRunner::with_local_engine(provider, executor, callback, cancel, max_steps, engine);
        let res = runner.run(&cmd_str).await;
        let metrics = runner.metrics();
        (res, metrics)
    });

    if let Ok(mut guard) = active_cancel_slot().lock() {
        *guard = None;
    }

    let badge = metrics.format_badge();
    let out = match result {
        Ok(summary) => json!({
            "ok": true,
            "summary": summary,
            "api_requests": metrics.api_requests,
            "input_tokens": metrics.input_tokens,
            "output_tokens": metrics.output_tokens,
            "handled_locally": metrics.handled_locally,
            "usage_badge": badge
        })
        .to_string(),
        Err(error) => json!({
            "ok": false,
            "error": error,
            "api_requests": metrics.api_requests,
            "input_tokens": metrics.input_tokens,
            "output_tokens": metrics.output_tokens,
            "handled_locally": metrics.handled_locally,
            "usage_badge": badge
        })
        .to_string(),
    };
    to_jstring(&mut env, &out)
}
