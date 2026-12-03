#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod anim;
#[cfg(windows)]
mod app;
#[cfg(windows)]
mod hotkeys;
#[cfg(windows)]
mod icons;
#[cfg(windows)]
mod image_bytes;
#[cfg(windows)]
mod layout;
mod markdown;
#[cfg(windows)]
mod math;
#[cfg(windows)]
mod overlay_win;
#[cfg(windows)]
mod platform;
#[cfg(windows)]
mod settings_ui;
mod state;
#[cfg(windows)]
mod theme;
#[cfg(windows)]
mod view;
#[cfg(windows)]
mod widgets;

fn main() {
    #[cfg(windows)]
    if let Err(error) = app::run() {
        let text = platform::to_wide(&error);
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::MessageBoxW(
                None,
                windows::core::PCWSTR(text.as_ptr()),
                windows::core::w!("拟物阅读"),
                windows::Win32::UI::WindowsAndMessaging::MB_ICONERROR,
            );
        }
    }
    #[cfg(not(windows))]
    eprintln!("拟物阅读仅支持 Windows。");
}
