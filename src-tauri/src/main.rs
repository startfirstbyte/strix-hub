// Windows console windows were not turned on in the release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    strix_app::run()
}
