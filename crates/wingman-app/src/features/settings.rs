//! Settings feature view containing solely the Language preference row.

use std::rc::Rc;

use gpui::{
    App, AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled,
    Window, div, px,
};
use gpui_material::theme::ColorRole;
use gpui_material::{
    ChoiceOption, ChoiceTile, DialogState, ListItemColors, ListItemStateColors, ListSection,
};
use gpui_material_symbols::Symbol;

use crate::i18n::{AppLocale, apply_locale};
use crate::icons::symbol_icon;
use crate::mock::MockStore;
use crate::theme::role_color;

type ToastFn = Rc<dyn Fn(SharedString, &mut Window, &mut App)>;

/// Settings view (single Language setting, zero page headline clutter).
pub struct SettingsView {
    store: Entity<MockStore>,
    language_menu: Entity<DialogState>,
    on_toast: ToastFn,
}

impl SettingsView {
    /// Creates the Settings view with retained dropdown menu state.
    pub fn new(
        store: Entity<MockStore>,
        on_toast: impl Fn(SharedString, &mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            store,
            language_menu: cx.new(DialogState::new),
            on_toast: Rc::new(on_toast),
        }
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locale = self.store.read(cx).locale;
        let store_select = self.store.clone();
        let on_toast = Rc::clone(&self.on_toast);

        let options = [
            ChoiceOption::new(
                AppLocale::ZhCn.as_tag(),
                rust_i18n::t!("settings.language_zh").into_owned(),
            ),
            ChoiceOption::new(
                AppLocale::EnUs.as_tag(),
                rust_i18n::t!("settings.language_en").into_owned(),
            ),
        ];

        div().size_full().px(px(28.)).py(px(20.)).child(
            div().w_full().max_w(px(760.)).mx_auto().child(
                ListSection::segmented("settings-general-section").item(
                    ChoiceTile::new(
                        "settings-language-tile",
                        rust_i18n::t!("settings.language_label").into_owned(),
                        options,
                        locale.as_tag(),
                    )
                    .leading(symbol_icon(Symbol::LANGUAGE))
                    .colors(ListItemColors {
                        normal: ListItemStateColors {
                            container: Some(role_color(ColorRole::SurfaceContainerLow, window, cx)),
                            ..ListItemStateColors::default()
                        },
                        ..ListItemColors::default()
                    })
                    .menu_state(&self.language_menu)
                    .on_select(move |selected, window, cx| {
                        let Some(next) = AppLocale::from_id(selected.as_ref()) else {
                            return;
                        };
                        let changed = store_select.update(cx, |s, cx| {
                            if s.locale == next {
                                return false;
                            }
                            s.locale = next;
                            cx.notify();
                            true
                        });
                        if changed {
                            apply_locale(next, cx);
                            let msg = rust_i18n::t!("settings.language_changed").into_owned();
                            on_toast(msg.into(), window, cx);
                        }
                    }),
                ),
            ),
        )
    }
}
