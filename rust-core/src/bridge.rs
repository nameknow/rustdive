use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::Notify;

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
