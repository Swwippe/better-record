//! Tauri's own build step, and how Google and Dropbox know this app.

/// Compiled in when they are known. They come from the environment (releases)
/// or from `sharing.env`, `NAME=value` lines, next to this file; without
/// them, the app is built without sharing. See `docs/sharing.md`.
const SHARING: [&str; 3] = ["BR_GOOGLE_CLIENT_ID", "BR_GOOGLE_CLIENT_SECRET", "BR_DROPBOX_APP_KEY"];

fn main() {
    println!("cargo:rerun-if-changed=sharing.env");
    let file = std::fs::read_to_string("sharing.env").unwrap_or_default();
    for name in SHARING {
        println!("cargo:rerun-if-env-changed={name}");
        let in_file = file
            .lines()
            .find_map(|l| l.trim().strip_prefix(name)?.strip_prefix('='));
        let value = std::env::var(name).ok().or(in_file.map(str::to_owned));
        if let Some(value) = value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty()) {
            println!("cargo:rustc-env={name}={value}");
        }
    }
    tauri_build::build();
}
