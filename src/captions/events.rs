// Only the macOS pipeline produces events; Linux builds exist for UI development.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use std::sync::Arc;

/// Output of one speech-recognition task. `task` identifies the task so that results from a
/// task that was rotated out (its final result can arrive late) never overwrite newer text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpeechEvent {
    /// Preliminary, cumulative text of the task so far. Replaces the previous partial.
    Partial { task: u64, text: String },
    /// Finalized text of the task. Becomes permanent.
    Final { task: u64, text: String },
}

/// Everything the native pipeline reports back to the application.
#[derive(Debug, Clone)]
pub enum Event {
    Speech(SpeechEvent),
    /// The capture/recognition pipeline died on its own (e.g. stream stopped by the system).
    Failed(String),
    /// Once a second: is any audio actually arriving? (A denied tap delivers silence, not an error.)
    Signal(bool),
}

/// Called from arbitrary native threads; must not block.
pub type EventSink = Arc<dyn Fn(Event) + Send + Sync>;
