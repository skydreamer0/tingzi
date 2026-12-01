#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(windows)]
#[path = "../gui_windows.rs"]
mod gui;
fn main() -> std::process::ExitCode {
    #[cfg(windows)]
    {
        gui::main_entry()
    }
    #[cfg(not(windows))]
    {
        eprintln!("B2 Lab Test Window requires Windows.");
        std::process::ExitCode::FAILURE
    }
}
