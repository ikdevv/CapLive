use crate::captions::events::EventSink;

/// Placeholder type so the UI layer compiles on Linux; a value can never be constructed.
pub struct Session(());

impl Session {
    pub fn restart_recognition(&self) {}
    pub fn stop(self, _flush: bool) {}
}

pub fn start_session(_sink: EventSink) -> Result<Session, String> {
    Err("System-audio captioning needs macOS 26 or newer (Core Audio tap + Apple Speech). \
         This build only supports UI development on this platform."
        .into())
}

pub fn next_task_floor() -> u64 {
    0
}

pub fn make_window_floating(_window: &slint::Window) {}

pub fn diagnostics() -> String {
    String::new()
}
