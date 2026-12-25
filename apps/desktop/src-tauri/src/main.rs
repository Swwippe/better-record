// Release builds are GUI apps; debug builds keep the console for logs.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    br_desktop::run();
}
