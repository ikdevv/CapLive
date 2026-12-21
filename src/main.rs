mod app;
mod captions;
mod platform;

fn main() -> Result<(), slint::PlatformError> {
    app::run()
}
