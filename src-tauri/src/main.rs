// Hide the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // The lists of `<select>` and of name suggestions are GTK menus, which the window's dark
    // theme doesn't reach.
    #[cfg(target_os = "linux")]
    if std::env::var_os("GTK_THEME").is_none() {
        // SAFETY: the first thing the program does, so no other thread reads the environment.
        unsafe { std::env::set_var("GTK_THEME", "Adwaita:dark") };
    }
    amethyst::app::run();
}
