use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::Notify;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunMetrics {
    pub api_requests: u32,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub handled_locally: bool,
}

impl RunMetrics {
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens.saturating_add(self.output_tokens)
    }

    pub fn format_badge(&self) -> String {
        if self.handled_locally && self.api_requests == 0 {
            "0 token · Yerel".to_string()
        } else {
            format!(
                "{} istek · {} in / {} out",
                self.api_requests,
                format_compact_count(self.input_tokens),
                format_compact_count(self.output_tokens)
            )
        }
    }
}

pub fn format_compact_count(n: u64) -> String {
    if n < 1_000 {
        n.to_string()
    } else if n < 1_000_000 {
        let tenths = (n + 50) / 100;
        let whole = tenths / 10;
        let frac = tenths % 10;
        if whole >= 1_000 {
            "1M".to_string()
        } else if frac == 0 {
            format!("{whole}K")
        } else {
            format!("{whole}.{frac}K")
        }
    } else {
        let tenths = (n + 50_000) / 100_000;
        let whole = tenths / 10;
        let frac = tenths % 10;
        if frac == 0 {
            format!("{whole}M")
        } else {
            format!("{whole}.{frac}M")
        }
    }
}

pub trait DeviceExecutor: Send + Sync {
    fn get_foreground_app(&self) -> Result<String, String>;
    fn dump_ui_xml(&self) -> Result<String, String>;
    fn take_screenshot_png(&self) -> Result<Vec<u8>, String>;
    fn tap(&self, x: i32, y: i32) -> Result<String, String>;
    fn long_press(&self, x: i32, y: i32, ms: u32) -> Result<String, String>;
    fn swipe(&self, x1: i32, y1: i32, x2: i32, y2: i32, ms: u32) -> Result<String, String>;
    fn type_text(&self, text: &str) -> Result<String, String>;
    fn press_key(&self, keycode: i32) -> Result<String, String>;
    fn open_app(&self, package_or_name: &str) -> Result<String, String>;
    fn run_shell(&self, command: &str) -> Result<String, String>;
    fn ask_user(&self, question: &str) -> Result<String, String>;
}

pub trait StatusCallback: Send + Sync {
    fn on_status(&self, step: u32, phase: &str, message: &str);
    fn on_usage(&self, _metrics: RunMetrics) {}
    fn on_finished(&self, summary: &str);
    fn on_error(&self, error: &str);
}

#[derive(Clone, Default)]
pub struct CancelHandle {
    cancelled: Arc<AtomicBool>,
    notify: Arc<Notify>,
}

impl CancelHandle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub async fn cancelled(&self) {
        loop {
            let notified = self.notify.notified();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}
