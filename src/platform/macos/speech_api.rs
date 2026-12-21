//! On-device streaming recognition through SFSpeechRecognizer.
//!
//! One `Recognizer` owns one SFSpeechRecognizer and a *sequence* of recognition tasks. A task
//! is replaced ("rotated") when it finishes on its own, on error, on Clear, and proactively
//! before Apple's per-task duration limit — this is what makes long sessions work. Every task
//! has a monotonically increasing id; the caption manager uses it to order and de-duplicate.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::AnyThread;
use objc2_avf_audio::AVAudioPCMBuffer;
use objc2_foundation::{NSError, NSLocale};
use objc2_speech::{
    SFSpeechAudioBufferRecognitionRequest, SFSpeechRecognitionResult, SFSpeechRecognitionTask,
    SFSpeechRecognitionTaskHint, SFSpeechRecognizer,
};

use super::diag;
use crate::captions::events::{Event, EventSink, SpeechEvent};

/// Rotate at the next natural pause once a task is this old...
const SOFT_ROTATE_AFTER: Duration = Duration::from_secs(45);
/// ...and unconditionally at this age (Apple documents roughly one minute per task).
const HARD_ROTATE_AFTER: Duration = Duration::from_secs(55);
/// A pause is "no partial change for this long".
const PAUSE: Duration = Duration::from_millis(700);
/// More than this many failed tasks inside `ERROR_WINDOW` means recognition is broken.
const MAX_ERRORS: usize = 5;
const ERROR_WINDOW: Duration = Duration::from_secs(10);

static NEXT_TASK: AtomicU64 = AtomicU64::new(1);

/// Id the next recognition task will get or exceed. See `CaptionManager::clear`.
pub fn next_task_floor() -> u64 {
    NEXT_TASK.load(Ordering::Acquire)
}

struct Current {
    id: u64,
    started: Instant,
    last_change: Instant,
    last_text: String,
    request: Retained<SFSpeechAudioBufferRecognitionRequest>,
    task: Retained<SFSpeechRecognitionTask>,
}

pub struct Recognizer {
    recognizer: Retained<SFSpeechRecognizer>,
    sink: EventSink,
    current: Mutex<Option<Current>>,
    stopped: AtomicBool,
    errors: Mutex<Vec<Instant>>,
}

// SAFETY: SFSpeechRecognizer and its requests/tasks are thread-safe; all mutable access to
// the current task goes through the `current` mutex.
unsafe impl Send for Recognizer {}
unsafe impl Sync for Recognizer {}

impl Recognizer {
    pub fn start(sink: EventSink) -> Result<Arc<Self>, String> {
        // SAFETY: plain Objective-C calls on freshly created objects.
        let recognizer = unsafe {
            let locale = NSLocale::currentLocale();
            SFSpeechRecognizer::initWithLocale(SFSpeechRecognizer::alloc(), &locale)
        }
        .ok_or("Speech recognition does not support the current system language.")?;

        let (available, on_device) =
            unsafe { (recognizer.isAvailable(), recognizer.supportsOnDeviceRecognition()) };
        if !on_device {
            // Never fall back to Apple's servers: refuse and explain how to install the model.
            return Err("On-device speech recognition is not installed for the current language. \
Open System Settings → Keyboard → Dictation, turn Dictation on and download the language once \
(this download needs internet; afterwards captions work fully offline), then try again."
                .into());
        }
        if !available {
            return Err("Speech recognition is temporarily unavailable. Try again in a moment.".into());
        }

        let this = Arc::new(Self {
            recognizer,
            sink,
            current: Mutex::new(None),
            stopped: AtomicBool::new(false),
            errors: Mutex::new(Vec::new()),
        });
        this.rotate();
        Ok(this)
    }

    /// Feeds one audio buffer to the active task; rotates the task when it is due.
    pub fn append(self: &Arc<Self>, buffer: &AVAudioPCMBuffer) {
        let due = {
            let guard = self.current.lock().unwrap();
            let Some(cur) = guard.as_ref() else { return };
            // Appended under the lock so `rotate` can never end this request mid-append.
            // SAFETY: valid request and PCM buffer; the call only enqueues the audio.
            unsafe { cur.request.appendAudioPCMBuffer(buffer) };
            let age = cur.started.elapsed();
            age > HARD_ROTATE_AFTER || (age > SOFT_ROTATE_AFTER && cur.last_change.elapsed() > PAUSE)
        };
        if due {
            self.rotate();
        }
    }

    /// Starts a new task and ends the old one; the old task still delivers its final text.
    pub fn rotate(self: &Arc<Self>) {
        if self.stopped.load(Ordering::Acquire) {
            return;
        }
        let new = self.new_task();
        let old = {
            let mut guard = self.current.lock().unwrap();
            if self.stopped.load(Ordering::Acquire) {
                drop(guard);
                // Lost a race with stop(): discard the task we just made.
                unsafe { new.task.cancel() };
                return;
            }
            guard.replace(new)
        };
        if let Some(old) = old {
            // SAFETY: ends the audio stream; the task then reports its final result.
            unsafe { old.request.endAudio() };
        }
    }

    pub fn stop(&self, flush: bool) {
        self.stopped.store(true, Ordering::Release);
        let cur = self.current.lock().unwrap().take();
        if let Some(cur) = cur {
            // SAFETY: valid objects. With `flush` the task keeps running just long enough to
            // deliver its final result (the result block holds what it needs); otherwise cancel.
            unsafe {
                cur.request.endAudio();
                if !flush {
                    cur.task.cancel();
                }
            }
        }
    }

    fn new_task(self: &Arc<Self>) -> Current {
        let id = NEXT_TASK.fetch_add(1, Ordering::AcqRel);
        diag::TASKS.fetch_add(1, Ordering::Relaxed);
        // SAFETY: configuring a request we exclusively own.
        let request = unsafe {
            let r = SFSpeechAudioBufferRecognitionRequest::new();
            r.setShouldReportPartialResults(true);
            // The offline guarantee: the framework must not use the network.
            r.setRequiresOnDeviceRecognition(true);
            r.setAddsPunctuation(true);
            r.setTaskHint(SFSpeechRecognitionTaskHint::Dictation);
            r
        };

        let sink = self.sink.clone();
        let weak: Weak<Self> = Arc::downgrade(self);
        let handler = RcBlock::new(move |result: *mut SFSpeechRecognitionResult, error: *mut NSError| {
            // SAFETY: the framework passes valid-or-null pointers valid for this call.
            let result = unsafe { result.as_ref() };
            let error = unsafe { error.as_ref() };

            let mut ended = error.is_some();
            if let Some(e) = error {
                diag::ERRORS.fetch_add(1, Ordering::Relaxed);
                diag::set_last_error(format!("{} (code {})", e.localizedDescription(), e.code()));
            }
            if let Some(result) = result {
                let (text, is_final) = unsafe {
                    (result.bestTranscription().formattedString().to_string(), result.isFinal())
                };
                if is_final {
                    diag::FINALS.fetch_add(1, Ordering::Relaxed);
                    ended = true;
                    sink(Event::Speech(SpeechEvent::Final { task: id, text }));
                } else {
                    diag::PARTIALS.fetch_add(1, Ordering::Relaxed);
                    if let Some(this) = weak.upgrade() {
                        this.note_partial(id, &text);
                    }
                    sink(Event::Speech(SpeechEvent::Partial { task: id, text }));
                }
            }
            if ended {
                if let Some(this) = weak.upgrade() {
                    let message = error.map(|e| e.localizedDescription().to_string());
                    this.task_ended(id, message);
                }
            }
        });

        // SAFETY: request and block are valid; the framework retains both for the task's life.
        let task = unsafe { self.recognizer.recognitionTaskWithRequest_resultHandler(&request, &handler) };
        let now = Instant::now();
        Current { id, started: now, last_change: now, last_text: String::new(), request, task }
    }

    fn note_partial(&self, id: u64, text: &str) {
        if let Some(cur) = self.current.lock().unwrap().as_mut() {
            if cur.id == id && cur.last_text != text {
                cur.last_text.clear();
                cur.last_text.push_str(text);
                cur.last_change = Instant::now();
            }
        }
    }

    /// A task finished by itself (final result, silence timeout, or error).
    fn task_ended(self: &Arc<Self>, id: u64, error: Option<String>) {
        if self.stopped.load(Ordering::Acquire) {
            return;
        }
        let is_current = self.current.lock().unwrap().as_ref().is_some_and(|c| c.id == id);
        if !is_current {
            return; // an already-rotated task delivering its tail
        }
        if let Some(message) = error {
            let mut errors = self.errors.lock().unwrap();
            let now = Instant::now();
            errors.retain(|t| now.duration_since(*t) < ERROR_WINDOW);
            errors.push(now);
            if errors.len() >= MAX_ERRORS {
                drop(errors);
                self.stopped.store(true, Ordering::Release);
                (self.sink)(Event::Failed(format!("Speech recognition keeps failing: {message}")));
                return;
            }
        }
        self.rotate();
    }
}
