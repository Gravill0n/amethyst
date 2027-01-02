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
    // On Wayland, WebKitGTK's DMA-BUF renderer can stop showing new frames for good while the app runs
    // on behind them, as reported on COSMIC and with NVIDIA's driver:
    // https://github.com/tauri-apps/tauri/issues/13498. `WEBKIT_DISABLE_DMABUF_RENDERER=0` brings it back.
    #[cfg(target_os = "linux")]
    if std::env::var_os("WAYLAND_DISPLAY").is_some()
        && std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none()
    {
        // SAFETY: as above, still before any other thread.
        unsafe { std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1") };
    }
    amethyst::app::run();
}
