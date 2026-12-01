fn main() {
    println!("cargo:rerun-if-env-changed=GOOGLE_DRIVE_API_KEY");
    tauri_build::build()
}
