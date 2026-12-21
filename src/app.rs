//! Wires the Slint windows to the native pipeline.
//!
//! Threading model: all UI state lives on the Slint event-loop thread. The native pipeline
//! (ScreenCaptureKit queue, Speech callbacks) only talks to us through an `EventSink`, which
//! updates the mutex-protected `CaptionManager` and posts one coalesced refresh to the UI.
//! Starting and stopping block on native completion handlers, so they run on short-lived
//! worker threads — never on the UI thread.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::captions::events::{Event, EventSink};
use crate::captions::manager::CaptionManager;
use crate::platform::{self, Session};

slint::include_modules!();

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
    main: MainWindow,
    floating: FloatingWindow,
    manager: Arc<Mutex<CaptionManager>>,
    refresh_pending: Arc<AtomicBool>,
    phase: RefCell<Phase>,
    /// Identifies the current start attempt so late events from an old session are ignored.
    generation: RefCell<u64>,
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
    let main = MainWindow::new()?;
    let floating = FloatingWindow::new()?;

    let app = Rc::new(App {
        main,
        floating,
        manager: Arc::new(Mutex::new(CaptionManager::default())),
        refresh_pending: Arc::new(AtomicBool::new(false)),
        phase: RefCell::new(Phase::Idle),
        generation: RefCell::new(0),
    });
    APP.with(|a| *a.borrow_mut() = Some(app.clone()));

    app.main.on_start(|| with_app(|a| a.start()));
    app.main.on_stop(|| with_app(|a| a.stop()));
    app.main.on_clear(|| with_app(|a| a.clear()));
    app.main.on_toggle_floating(|| with_app(|a| a.toggle_floating()));
    app.main.on_font_size_changed(|size| {
        with_app(|a| a.floating.set_caption_font_size(size));
    });
    app.floating.on_font_step(|dir| {
        with_app(|a| {
            let size = (a.main.get_caption_font_size() + 2.0 * dir as f32).clamp(14.0, 96.0);
            a.main.set_caption_font_size(size);
        });
    });
    app.main.window().on_close_requested(|| {
        let _ = slint::quit_event_loop();
        slint::CloseRequestResponse::HideWindow
    });

    app.main.show()?;
    slint::run_event_loop_until_quit()?;

    // Release every native resource before the process exits.
    let phase = std::mem::replace(&mut *app.phase.borrow_mut(), Phase::Idle);
    if let Phase::Running(session) = phase {
        session.stop(false);
    }
    let _ = app.floating.hide();
    APP.with(|a| *a.borrow_mut() = None);
    Ok(())
}

impl App {
    fn set_state(&self, state: CaptureState, message: &str) {
        self.main.set_state(state);
        self.main.set_status(SharedString::from(message));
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
            "Starting… macOS may ask for Screen & System Audio Recording and Speech Recognition access.",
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
                self.set_state(CaptureState::Running, "Captioning system audio · on-device · offline");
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

    fn clear(self: &Rc<Self>) {
        // Floor first: tasks created by the restart below get ids >= floor and stay visible.
        let floor = platform::next_task_floor();
        self.manager.lock().unwrap().clear(floor);
        if let Phase::Running(session) = &*self.phase.borrow() {
            session.restart_recognition();
        }
        self.refresh();
    }

    fn toggle_floating(&self) {
        if self.floating.window().is_visible() {
            let _ = self.floating.hide();
        } else if self.floating.show().is_ok() {
            self.floating.set_caption_font_size(self.main.get_caption_font_size());
            platform::make_window_floating(self.floating.window());
        }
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
        self.main.set_captions(model.clone());
        self.floating.set_captions(model);
    }
}
