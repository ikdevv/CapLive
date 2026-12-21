//! Platform seam. Everything that touches ScreenCaptureKit / Speech lives under `macos`.
//! Other platforms get an honest "unsupported" error — there is no emulation of capture.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{make_window_floating, next_task_floor, start_session, Session};

#[cfg(not(target_os = "macos"))]
mod unsupported;
#[cfg(not(target_os = "macos"))]
pub use unsupported::{make_window_floating, next_task_floor, start_session, Session};
