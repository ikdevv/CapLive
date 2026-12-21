//! Platform seam. Everything that touches Core Audio / Speech lives under `macos`.
//! Other platforms get an honest "unsupported" error — there is no emulation of capture.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{diagnostics, make_window_floating, next_task_floor, start_session, Session};

#[cfg(not(target_os = "macos"))]
mod unsupported;
#[cfg(not(target_os = "macos"))]
pub use unsupported::{diagnostics, make_window_floating, next_task_floor, start_session, Session};
