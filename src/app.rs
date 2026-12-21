//! Wires the Slint windows to the native pipeline.
//!
//! Threading model: all UI state lives on the Slint event-loop thread. The native pipeline
//! (Core Audio queue, Speech callbacks) only talks to us through an `EventSink`, which
//! updates the mutex-protected `CaptionManager` and posts one coalesced refresh to the UI.
//! Starting and stopping block on native completion handlers, so they run on short-lived
//! worker threads — never on the UI thread.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::captions::events::{Event, EventSink};
use crate::captions::manager::CaptionManager;
use crate::platform::{self, Session};

slint::include_modules!();

const DEFAULT_FONT: f32 = 28.0;
const MIN_FONT: f32 = 14.0;
const MAX_FONT: f32 = 96.0;
/// Seconds of running without any caption before diagnostics appear in the panel.
const DIAG_AFTER_SECS: u32 = 10;
const RUNNING: &str = "Captioning system audio · on-device · offline";
/// Seconds of pure silence before suggesting a permission problem.
const SILENCE_WARN_AFTER: u32 = 6;
const NO_SIGNAL: &str = "Running, but no audio is arriving. Play something — or allow CapLive under \
Privacy & Security → Screen & System Audio Recording → System Audio Recording Only.";

enum Phase {
    Idle,
    /// Worker thread is bringing the pipeline up.
    Starting,
    Running(Session),
    /// Worker thread is tearing the pipeline down (or a start was cancelled mid-flight).
    /// Start is refused in this phase, so two sessions can never overlap.
    Stopping,
}

struct App {
    panel: CaptionWindow,
    settings: SettingsWindow,
    font_size: Cell<f32>,
    manager: Arc<Mutex<CaptionManager>>,
    refresh_pending: Arc<AtomicBool>,
    phase: RefCell<Phase>,
    /// Identifies the current start attempt so late events from an old session are ignored.
    generation: RefCell<u64>,
    /// Consecutive seconds without any audio while Running.
    silent_secs: Cell<u32>,
    /// Seconds since the current session started running.
    running_secs: Cell<u32>,
    /// True while the panel notice shows diagnostics instead of a normal message.
    diag_shown: Cell<bool>,
    ticker: slint::Timer,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

fn with_app(f: impl FnOnce(&Rc<App>)) {
    let app = APP.with(|a| a.borrow().clone());
    if let Some(app) = app {
        f(&app);
    }
}

fn post_to_ui(f: impl FnOnce(&Rc<App>) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with_app(f));
}

pub fn run() -> Result<(), slint::PlatformError> {
    let panel = CaptionWindow::new()?;
    let settings = SettingsWindow::new()?;

    let app = Rc::new(App {
        panel,
        settings,
        font_size: Cell::new(DEFAULT_FONT),
        manager: Arc::new(Mutex::new(CaptionManager::default())),
        refresh_pending: Arc::new(AtomicBool::new(false)),
        phase: RefCell::new(Phase::Idle),
        generation: RefCell::new(0),
        silent_secs: Cell::new(0),
        running_secs: Cell::new(0),
        diag_shown: Cell::new(false),
        ticker: slint::Timer::default(),
    });
    APP.with(|a| *a.borrow_mut() = Some(app.clone()));

    app.panel.on_toggle(|| with_app(|a| a.toggle()));
    app.panel.on_open_settings(|| with_app(|a| a.open_settings()));
    app.panel.on_font_step(|dir| with_app(|a| a.step_font(dir)));
    app.settings.on_font_step(|dir| with_app(|a| a.step_font(dir)));
    app.settings.on_clear(|| with_app(|a| a.clear()));
    // The caption panel is the app: closing it quits (and closes settings with it).
    app.panel.window().on_close_requested(|| {
        let _ = slint::quit_event_loop();
        slint::CloseRequestResponse::HideWindow
    });

    app.ticker.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(1), || {
        with_app(|a| a.tick())
    });
    app.apply_font();
    app.panel.show()?;
    platform::make_window_floating(app.panel.window());
    slint::run_event_loop_until_quit()?;

    // Release every native resource before the process exits.
    let phase = std::mem::replace(&mut *app.phase.borrow_mut(), Phase::Idle);
    if let Phase::Running(session) = phase {
        session.stop(false);
    }
    let _ = app.settings.hide();
    APP.with(|a| *a.borrow_mut() = None);
    Ok(())
}

impl App {
    /// `message` goes to the settings window; the panel only shows it when the user needs to act.
    fn set_state(&self, state: CaptureState, message: &str) {
        self.diag_shown.set(false);
        self.panel.set_state(state);
        self.settings.set_state(state);
        self.settings.set_status(SharedString::from(message));
        let show = matches!(state, CaptureState::Starting | CaptureState::Error) || message == NO_SIGNAL;
        self.panel.set_notice(SharedString::from(if show { message } else { "" }));
    }

    /// Once a second: refresh diagnostics, and if a running session has produced no captions
    /// for a while, show the counters in the panel so the cause can be read off the screen.
    fn tick(&self) {
        if !matches!(*self.phase.borrow(), Phase::Running(_)) {
            return;
        }
        let secs = self.running_secs.get() + 1;
        self.running_secs.set(secs);
        let diagnostics = platform::diagnostics();
        self.settings.set_diagnostics(SharedString::from(diagnostics.as_str()));

        let no_captions = self.manager.lock().unwrap().lines().is_empty();
        if no_captions && secs >= DIAG_AFTER_SECS && self.silent_secs.get() < SILENCE_WARN_AFTER {
            self.diag_shown.set(true);
            self.panel.set_notice(SharedString::from(format!("No captions yet.\n{diagnostics}")));
        } else if self.diag_shown.get() && !no_captions {
            self.diag_shown.set(false);
            self.panel.set_notice(SharedString::new());
        }
    }

    fn toggle(self: &Rc<Self>) {
        let idle = matches!(*self.phase.borrow(), Phase::Idle);
        if idle {
            self.start();
        } else {
            self.stop();
        }
    }

    fn open_settings(&self) {
        if self.settings.show().is_ok() {
            platform::make_window_floating(self.settings.window());
        }
    }

    fn step_font(&self, dir: i32) {
        let size = (self.font_size.get() + 2.0 * dir as f32).clamp(MIN_FONT, MAX_FONT);
        self.font_size.set(size);
        self.apply_font();
    }

    fn apply_font(&self) {
        self.panel.set_caption_font_size(self.font_size.get());
        self.settings.set_caption_font_size(self.font_size.get());
    }

    fn start(self: &Rc<Self>) {
        if !matches!(*self.phase.borrow(), Phase::Idle) {
            return;
        }
        *self.phase.borrow_mut() = Phase::Starting;
        let generation = {
            let mut g = self.generation.borrow_mut();
            *g += 1;
            *g
        };
        self.set_state(
            CaptureState::Starting,
            "Starting… macOS may ask for System Audio Recording and Speech Recognition access.",
        );

        let sink = self.make_sink(generation);
        std::thread::spawn(move || {
            let result = platform::start_session(sink);
            post_to_ui(move |app| app.started(generation, result));
        });
    }

    fn started(self: &Rc<Self>, generation: u64, result: Result<Session, String>) {
        if generation != *self.generation.borrow() {
            if let Ok(session) = result {
                std::thread::spawn(move || session.stop(false));
            }
            return;
        }
        let was_cancelled = matches!(*self.phase.borrow(), Phase::Stopping);
        match result {
            Ok(session) if was_cancelled => {
                std::thread::spawn(move || {
                    session.stop(false);
                    post_to_ui(|app| app.stopped(None));
                });
            }
            Ok(session) => {
                *self.phase.borrow_mut() = Phase::Running(session);
                self.silent_secs.set(0);
                self.running_secs.set(0);
                self.set_state(CaptureState::Running, RUNNING);
            }
            Err(_) if was_cancelled => self.stopped(None),
            Err(message) => self.stopped(Some(message)),
        }
    }

    fn stop(self: &Rc<Self>) {
        let previous = std::mem::replace(&mut *self.phase.borrow_mut(), Phase::Stopping);
        match previous {
            Phase::Running(session) => {
                self.set_state(CaptureState::Stopping, "Stopping…");
                std::thread::spawn(move || {
                    session.stop(true);
                    post_to_ui(|app| app.stopped(None));
                });
            }
            Phase::Starting => self.set_state(CaptureState::Stopping, "Stopping…"),
            other => *self.phase.borrow_mut() = other,
        }
    }

    /// Pipeline is fully down. `error` is shown instead of the idle state when present.
    fn stopped(&self, error: Option<String>) {
        *self.phase.borrow_mut() = Phase::Idle;
        match error {
            Some(message) => self.set_state(CaptureState::Error, &message),
            None => self.set_state(CaptureState::Idle, "Idle"),
        }
    }

    /// The native pipeline died on its own.
    fn failed(self: &Rc<Self>, generation: u64, message: String) {
        if generation != *self.generation.borrow() {
            return;
        }
        let previous = std::mem::replace(&mut *self.phase.borrow_mut(), Phase::Stopping);
        match previous {
            Phase::Running(session) => {
                std::thread::spawn(move || {
                    session.stop(false);
                    post_to_ui(move |app| app.stopped(Some(message)));
                });
            }
            other => *self.phase.borrow_mut() = other,
        }
    }

    /// Once-a-second report from the capture: is any audio arriving?
    fn signal(&self, generation: u64, has_audio: bool) {
        if generation != *self.generation.borrow() || !matches!(*self.phase.borrow(), Phase::Running(_)) {
            return;
        }
        if has_audio {
            if self.silent_secs.replace(0) >= SILENCE_WARN_AFTER {
                self.set_state(CaptureState::Running, RUNNING);
            }
        } else {
            let silent = self.silent_secs.get() + 1;
            self.silent_secs.set(silent);
            if silent == SILENCE_WARN_AFTER {
                self.set_state(CaptureState::Running, NO_SIGNAL);
            }
        }
    }

    fn clear(self: &Rc<Self>) {
        // Floor first: tasks created by the restart below get ids >= floor and stay visible.
        let floor = platform::next_task_floor();
        self.manager.lock().unwrap().clear(floor);
        if let Phase::Running(session) = &*self.phase.borrow() {
            session.restart_recognition();
        }
        self.refresh();
    }

    fn make_sink(&self, generation: u64) -> EventSink {
        let manager = self.manager.clone();
        let pending = self.refresh_pending.clone();
        Arc::new(move |event| match event {
            Event::Speech(speech) => {
                let changed = manager.lock().unwrap().apply(speech);
                // Coalesce: many partials per second collapse into one UI refresh.
                if changed && !pending.swap(true, Ordering::AcqRel) {
                    post_to_ui(|app| app.refresh());
                }
            }
            Event::Signal(has_audio) => post_to_ui(move |app| app.signal(generation, has_audio)),
            Event::Failed(message) => post_to_ui(move |app| app.failed(generation, message)),
        })
    }

    fn refresh(&self) {
        self.refresh_pending.store(false, Ordering::Release);
        let lines = self.manager.lock().unwrap().lines();
        let captions: Vec<Caption> = lines
            .into_iter()
            .map(|l| Caption { text: l.text.into(), is_final: l.is_final })
            .collect();
        let model = ModelRc::new(VecModel::from(captions));
        debug_assert!(model.row_count() <= 1000);
        self.settings.set_can_clear(model.row_count() > 0);
        self.panel.set_captions(model);
    }
}
