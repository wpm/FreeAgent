fn main() {
    // Only the desktop app is a Tauri app.
    #[cfg(feature = "desktop")]
    tauri_build::build()
}
