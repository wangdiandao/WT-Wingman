//! WT-Wingman desktop application binary entrypoint.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use gpui::{AppContext, QuitMode, TaskExt as _, WindowAppearance};
use gpui_material::MaterialRoot;
use wingman_app::{AppLocale, AppShell, apply_locale, build_theme, main_window_options};

fn main() {
    gpui_platform::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx| {
            gpui_material::init(build_theme(WindowAppearance::Light), cx);
            apply_locale(AppLocale::ZhCn, cx);
            let options = main_window_options(cx);
            MaterialRoot::open_window(options, cx, |window, cx| {
                gpui_material::foundation::set_material_theme(build_theme(window.appearance()), cx);
                cx.new(|cx| AppShell::new(window, cx))
            })
            .detach_and_log_err(cx);
        });
}
