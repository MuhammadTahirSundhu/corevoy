fn main() {
    // Only these commands exist for the window; each one also needs a permission in capabilities/main.json.
    let commands = tauri_build::AppManifest::new().commands(&["call", "line_open", "take_link", "pick_folder", "pick_file", "open_installed_apps"]);
    if let Err(e) = tauri_build::try_build(tauri_build::Attributes::new().app_manifest(commands)) {
        eprintln!("{e:#}");
        std::process::exit(1);
    }
}
