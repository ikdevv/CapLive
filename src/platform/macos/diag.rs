//! Live counters so "no captions" can be diagnosed from inside the app (shown in Settings and,
//! when nothing has been recognised for a while, in the caption panel). Counts only — never
//! audio or text content.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;

pub static CALLBACKS: AtomicU64 = AtomicU64::new(0);
pub static FRAMES: AtomicU64 = AtomicU64::new(0);
/// Peak of the most recent one-second window, in thousandths.
pub static PEAK_MILLI: AtomicU32 = AtomicU32::new(0);
pub static TASKS: AtomicU64 = AtomicU64::new(0);
pub static PARTIALS: AtomicU64 = AtomicU64::new(0);
pub static FINALS: AtomicU64 = AtomicU64::new(0);
pub static ERRORS: AtomicU64 = AtomicU64::new(0);
static FORMAT: Mutex<String> = Mutex::new(String::new());
static LAST_ERROR: Mutex<String> = Mutex::new(String::new());

pub fn reset() {
    for c in [&CALLBACKS, &FRAMES, &TASKS, &PARTIALS, &FINALS, &ERRORS] {
        c.store(0, Relaxed);
    }
    PEAK_MILLI.store(0, Relaxed);
    FORMAT.lock().unwrap().clear();
    LAST_ERROR.lock().unwrap().clear();
}

pub fn set_format(text: String) {
    *FORMAT.lock().unwrap() = text;
}

pub fn set_last_error(text: String) {
    *LAST_ERROR.lock().unwrap() = text;
}

pub fn summary() -> String {
    let mut s = format!(
        "Audio: {} · {} callbacks, {} frames, peak {:.3}\nSpeech: {} tasks, {} partial, {} final, {} errors",
        FORMAT.lock().unwrap(),
        CALLBACKS.load(Relaxed),
        FRAMES.load(Relaxed),
        PEAK_MILLI.load(Relaxed) as f32 / 1000.0,
        TASKS.load(Relaxed),
        PARTIALS.load(Relaxed),
        FINALS.load(Relaxed),
        ERRORS.load(Relaxed),
    );
    let err = LAST_ERROR.lock().unwrap();
    if !err.is_empty() {
        s.push_str("\nLast speech error: ");
        s.push_str(&err);
    }
    s
}
