//! WT-Wingman desktop application binary entrypoint.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use gpui::{AppContext, QuitMode, TaskExt as _, WindowAppearance};
use gpui_material::MaterialRoot;
use wingman_app::{
    AppShell, AppStore, apply_locale, build_theme, main_window_options, parse_cli_data_dir,
};

fn main() {
    let cli_data_dir = parse_cli_data_dir(std::env::args());
    let initial_store = AppStore::open_default(cli_data_dir.as_deref())
        .expect("failed to initialize WT-Wingman core store");

    gpui_platform::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx| {
            let initial_locale = initial_store.locale();
            gpui_material::init(build_theme(WindowAppearance::Light), cx);
            apply_locale(initial_locale, cx);

            let store = cx.new(|_| initial_store);
            let options = main_window_options(cx);
            MaterialRoot::open_window(options, cx, move |window, cx| {
                gpui_material::foundation::set_material_theme(build_theme(window.appearance()), cx);
                cx.new(|cx| AppShell::new(store.clone(), window, cx))
            })
            .detach_and_log_err(cx);
        });
}
