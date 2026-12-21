//! Native always-on-top behaviour. Slint's `always-on-top` sets a floating level, but captions
//! should also stay visible over full-screen apps and in every Space, which needs NSWindow.

use objc2_app_kit::{NSStatusWindowLevel, NSView, NSWindowCollectionBehavior};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub fn make_window_floating(window: &slint::Window) {
    let handle = window.window_handle();
    let Ok(raw) = handle.window_handle().map(|h| h.as_raw()) else { return };
    let RawWindowHandle::AppKit(appkit) = raw else { return };

    // SAFETY: winit/Slint guarantee `ns_view` is a live NSView for the lifetime of `handle`,
    // and this runs on the main (UI) thread.
    let view: &NSView = unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
    let Some(ns_window) = view.window() else { return };
    ns_window.setLevel(NSStatusWindowLevel);
    ns_window.setHidesOnDeactivate(false);
    ns_window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary,
    );
}
