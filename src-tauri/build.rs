/// Executes the Tauri build script.
fn main() {
    // `include_image!` in `tray.rs` does not track the source PNG.
    println!("cargo:rerun-if-changed=icons/32x32.png");
    tauri_build::build()
}
