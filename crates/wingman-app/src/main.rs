//! WT-Wingman desktop application binary entrypoint.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use gpui::{AppContext, QuitMode, TaskExt as _, WindowAppearance};
use gpui_material::MaterialRoot;
use wingman_app::{
    AppShell, AppStore, apply_locale, build_theme_with, main_window_options, parse_cli_data_dir,
};

fn main() {
    let cli_data_dir = parse_cli_data_dir(std::env::args());
    let initial_store = AppStore::open_default(cli_data_dir.as_deref())
        .expect("failed to initialize WT-Wingman core store");

    gpui_platform::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx| {
            let initial_locale = initial_store.locale();
            let initial_mode = initial_store.theme_mode();
            let initial_seed = initial_store.theme_seed();
            let initial_density = initial_store.ui_density();
            gpui_material::init(
                build_theme_with(
                    initial_mode,
                    WindowAppearance::Light,
                    initial_seed,
                    initial_density,
                ),
                cx,
            );
            wingman_editor::init(cx);
            apply_locale(initial_locale, cx);

            let store = cx.new(|_| initial_store);
            let options = main_window_options(cx);
            MaterialRoot::open_window(options, cx, move |window, cx| {
                let s = store.read(cx);
                gpui_material::foundation::set_material_theme(
                    build_theme_with(
                        s.theme_mode(),
                        window.appearance(),
                        s.theme_seed(),
                        s.ui_density(),
                    ),
                    cx,
                );
                cx.new(|cx| AppShell::new(store.clone(), window, cx))
            })
            .detach_and_log_err(cx);
        });
}
