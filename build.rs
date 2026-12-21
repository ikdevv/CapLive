fn main() {
    slint_build::compile("ui/main.slint").expect("Slint compilation failed");

    // A bare (non-.app) binary has no Info.plist, and macOS aborts processes that touch
    // Speech Recognition without NSSpeechRecognitionUsageDescription. Embedding the plist in
    // the Mach-O makes `cargo run` work; the .app bundle script ships the same file.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let plist = format!("{}/resources/Info.plist", env!("CARGO_MANIFEST_DIR"));
        println!("cargo:rerun-if-changed=resources/Info.plist");
        println!("cargo:rustc-link-arg=-Wl,-sectcreate,__TEXT,__info_plist,{plist}");
    }
}
