//! Sniffing & Import Confirmation SideSheet (`Sheet` with `SheetEdge::End`, `SheetMode::Modal`,
//! `SheetPlacement::Detached`).

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Entity, InteractiveElement, IntoElement, ParentElement, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_material::theme::ColorRole;
use gpui_material::{
    Banner, Button, Checkbox, CheckboxState, Chip, ControlSize, DialogCloseReason, DialogState,
    Divider, Radio, Scrollbar, SemanticTone, Sheet, SheetEdge, SheetMode, SheetPlacement, Text,
    TextField, TextFieldState,
};
use gpui_material_symbols::Symbol;
use wingman_core::{
    ImportVariant, LocParadigm, ModKind, SightScope, SniffOutcome, SniffResult, SniffWarning,
    VariantMetadata,
};

use crate::components::tonal_pill;
use crate::icons::symbol_icon;
use crate::store::{format_bytes, localized_vehicle_name};
use crate::theme::role_color;

/// Active import confirmation session rendered inside the floating M3 SideSheet.
#[derive(Debug, Clone)]
pub struct ImportSession {
    /// Complete sniff result from `WingmanCore::sniff_path`.
    pub plan: SniffResult,
    /// Detected mod category.
    pub kind: ModKind,
    /// Selectable variants discovered inside the package.
    pub variants: Vec<ImportVariant>,
    /// Whether variants are mutually exclusive (radio) or multi-selectable (checkbox).
    pub mutually_exclusive: bool,
    /// Currently selected variant IDs.
    pub selected_ids: BTreeSet<String>,
    /// Whether to automatically enable imported mod(s) in the active playset.
    pub enable_in_playset: bool,
    /// Whether to include unreferenced extra CSVs inside Paradigm A modular packs.
    pub include_unreferenced_csvs: bool,
    /// When importing bare sights: `true` = `all_tanks`, `false` = custom vehicle IDs from text field.
    pub sight_scope_all_tanks: bool,
    /// `true` when importing a structured `UserSights/<target>/` pack whose directory layout is
    /// preserved verbatim (read-only summary, no editable scope override).
    pub sight_has_usersights_structure: bool,
    /// `true` when bare sight `.blk` file(s) lack an enabled `matchExpClass` declaration.
    pub sight_missing_match_exp_class: bool,
    /// Real target directory names discovered inside a structured `UserSights/` package.
    pub sight_vehicle_targets: Vec<String>,
    /// When `true` and importing a bare sight to `all_tanks`, auto-inject standard `matchExpClass`.
    pub auto_add_match_exp_class: bool,
    /// Initial custom vehicle IDs string derived from `suggested_scope`.
    pub initial_sight_vehicles: String,
    /// `true` while committing this import on a background thread.
    pub committing: bool,
}

impl ImportSession {
    /// Builds an [`ImportSession`] from a `SniffOutcome::Ready` result.
    pub fn from_ready(plan: SniffResult, has_active_playset: bool) -> Option<Self> {
        let SniffOutcome::Ready {
            kind,
            variants,
            mutually_exclusive,
        } = plan.outcome.clone()
        else {
            return None;
        };

        let mut selected_ids: BTreeSet<String> = variants
            .iter()
            .filter(|v| v.selected_by_default)
            .map(|v| v.id.clone())
            .collect();
        if selected_ids.is_empty()
            && let Some(first) = variants.first()
        {
            selected_ids.insert(first.id.clone());
        }
        if mutually_exclusive && selected_ids.len() > 1 {
            let first = selected_ids.iter().next().cloned();
            selected_ids.clear();
            if let Some(id) = first {
                selected_ids.insert(id);
            }
        }

        let mut sight_scope_all_tanks = true;
        let mut sight_has_usersights_structure = false;
        let mut sight_missing_match_exp_class = false;
        let mut sight_vehicle_targets = Vec::new();
        let mut auto_add_match_exp_class = false;
        let mut initial_sight_vehicles = String::new();
        if kind == ModKind::Sight
            && let Some(VariantMetadata::Sight {
                suggested_scope,
                has_usersights_structure,
                vehicle_targets,
                missing_match_exp_class,
                ..
            }) = variants.first().map(|v| &v.metadata)
        {
            sight_has_usersights_structure = *has_usersights_structure;
            sight_missing_match_exp_class = *missing_match_exp_class;
            sight_vehicle_targets = vehicle_targets.clone();
            auto_add_match_exp_class = *missing_match_exp_class && !*has_usersights_structure;

            if !*has_usersights_structure {
                match suggested_scope {
                    SightScope::AllTanks => {
                        sight_scope_all_tanks = true;
                    }
                    SightScope::Vehicles(list) => {
                        sight_scope_all_tanks = false;
                        initial_sight_vehicles = list.join(", ");
                    }
                }
            }
        }

        Some(Self {
            plan,
            kind,
            variants,
            mutually_exclusive,
            selected_ids,
            enable_in_playset: has_active_playset,
            include_unreferenced_csvs: false,
            sight_scope_all_tanks,
            sight_has_usersights_structure,
            sight_missing_match_exp_class,
            sight_vehicle_targets,
            auto_add_match_exp_class,
            initial_sight_vehicles,
            committing: false,
        })
    }

    /// Toggles or selects a variant ID according to `mutually_exclusive`.
    pub fn toggle_variant(&mut self, id: &str) {
        if self.mutually_exclusive {
            self.selected_ids.clear();
            self.selected_ids.insert(id.to_owned());
        } else if !self.selected_ids.remove(id) {
            self.selected_ids.insert(id.to_owned());
        }
    }

    /// Toggles all variants when `!mutually_exclusive`.
    pub fn toggle_all(&mut self) {
        if self.mutually_exclusive {
            return;
        }
        if self.selected_ids.len() == self.variants.len() {
            self.selected_ids.clear();
        } else {
            self.selected_ids = self.variants.iter().map(|v| v.id.clone()).collect();
        }
    }

    /// Returns selected variant IDs in original package order.
    pub fn ordered_selected_ids(&self) -> Vec<String> {
        self.variants
            .iter()
            .filter(|v| self.selected_ids.contains(&v.id))
            .map(|v| v.id.clone())
            .collect()
    }

    /// Returns whether this session has an `UnreferencedLocCsvs` warning.
    pub fn has_unreferenced_loc_csvs(&self) -> bool {
        self.plan
            .warnings
            .iter()
            .any(|w| matches!(w, SniffWarning::UnreferencedLocCsvs { .. }))
    }

    /// Computes optional [`SightScope`] override from UI state when importing bare sights.
    /// Returns `None` for structured `UserSights/<target>/` packages whose layout is preserved.
    pub fn resolve_sight_scope_override(&self, custom_vehicles_raw: &str) -> Option<SightScope> {
        if self.kind != ModKind::Sight || self.sight_has_usersights_structure {
            return None;
        }
        if self.sight_scope_all_tanks {
            Some(SightScope::AllTanks)
        } else {
            let vehicles: Vec<String> = custom_vehicles_raw
                .split([',', ';', '\n'])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            if vehicles.is_empty() {
                None
            } else {
                Some(SightScope::Vehicles(vehicles))
            }
        }
    }

    /// Returns whether bare sight `.blk` files should automatically receive standard ground
    /// `matchExpClass` entries during import.
    pub const fn should_auto_add_match_exp_class(&self) -> bool {
        matches!(self.kind, ModKind::Sight)
            && !self.sight_has_usersights_structure
            && self.sight_scope_all_tanks
            && self.auto_add_match_exp_class
    }
}

/// Returns `true` when a `SniffOutcome::Ready` package should open the confirmation SideSheet
/// instead of committing silently (multiple variants, security/missing-asset warnings, or bare
/// sights lacking `matchExpClass`).
pub fn needs_confirmation_sheet(plan: &SniffResult) -> bool {
    let SniffOutcome::Ready { variants, .. } = &plan.outcome else {
        return false;
    };
    if variants.len() > 1 {
        return true;
    }
    if !plan.warnings.is_empty() {
        return true;
    }
    variants.iter().any(|v| {
        matches!(
            v.metadata,
            VariantMetadata::Sight {
                missing_match_exp_class: true,
                ..
            }
        )
    })
}

/// Action callback taking no payload.
pub type SheetActionFn = Rc<dyn Fn(&mut Window, &mut App)>;
/// Callback taking a string identifier.
pub type SheetIdFn = Rc<dyn Fn(String, &mut Window, &mut App)>;
/// Callback taking a boolean state change.
pub type SheetBoolFn = Rc<dyn Fn(bool, &mut Window, &mut App)>;
/// Callback invoked when the sheet closes.
pub type SheetClosedFn = Rc<dyn Fn(DialogCloseReason, &mut Window, &mut App)>;

/// Callbacks wired into the Import Confirmation SideSheet.
#[derive(Clone)]
pub struct ImportSheetCallbacks {
    /// Toggle or select a variant ID.
    pub on_toggle_variant: SheetIdFn,
    /// Toggle select-all (multi-variant non-exclusive packages).
    pub on_toggle_all: SheetActionFn,
    /// Toggle enable-in-active-playset.
    pub on_toggle_enable: SheetBoolFn,
    /// Toggle include-unreferenced-CSVs.
    pub on_toggle_unreferenced: SheetBoolFn,
    /// Switch sight scope mode (`true` = all_tanks, `false` = custom vehicles).
    pub on_set_sight_scope_all: SheetBoolFn,
    /// Toggle automatic `matchExpClass` injection for bare sights targeting `all_tanks`.
    pub on_toggle_auto_match_exp_class: SheetBoolFn,
    /// Confirm and start committing import.
    pub on_confirm: SheetActionFn,
    /// Cancel and close the sheet.
    pub on_cancel: SheetActionFn,
    /// Called when the sheet closes by any reason.
    pub on_closed: SheetClosedFn,
}

/// Renders the docked modal Import Confirmation `Sheet` on the end edge.
#[allow(clippy::too_many_arguments)]
pub fn render_import_sheet(
    sheet_state: &Entity<DialogState>,
    session: Option<&ImportSession>,
    active_playset_name: Option<&str>,
    vehicle_names: &BTreeMap<String, String>,
    sight_scope_input: &Entity<TextFieldState>,
    scroll: &ScrollHandle,
    callbacks: ImportSheetCallbacks,
    window: &Window,
    cx: &App,
) -> Sheet {
    let body = if let Some(sess) = session {
        render_sheet_body(
            sess,
            active_playset_name,
            vehicle_names,
            sight_scope_input,
            scroll,
            &callbacks,
            window,
            cx,
        )
        .into_any_element()
    } else {
        div().into_any_element()
    };

    let selected_count = session.map_or(0, |s| s.selected_ids.len());
    let committing = session.is_some_and(|s| s.committing);
    let confirm_label = if selected_count > 1 {
        rust_i18n::t!("import.confirm_btn_count", count = selected_count).into_owned()
    } else {
        rust_i18n::t!("import.confirm_btn").into_owned()
    };

    let on_cancel = Rc::clone(&callbacks.on_cancel);
    let on_confirm = Rc::clone(&callbacks.on_confirm);
    let footer = div()
        .w_full()
        .flex()
        .items_center()
        .justify_end()
        .gap(px(10.))
        .child(
            Button::text(
                "import-sheet-cancel",
                rust_i18n::t!("material.cancel").into_owned(),
            )
            .size(ControlSize::Small)
            .disabled(committing)
            .on_activate(move |window, cx| on_cancel(window, cx)),
        )
        .child(
            Button::filled("import-sheet-confirm", confirm_label)
                .size(ControlSize::Small)
                .disabled(selected_count == 0 || committing)
                .loading(committing)
                .on_activate(move |window, cx| on_confirm(window, cx)),
        );

    let on_closed = Rc::clone(&callbacks.on_closed);
    Sheet::new(
        "wingman-import-sheet",
        sheet_state,
        rust_i18n::t!("import.sheet_title").into_owned(),
        body,
    )
    .edge(SheetEdge::End)
    .mode(SheetMode::Modal)
    .placement(SheetPlacement::Docked)
    .extent(px(450.))
    .max_width(px(480.))
    .show_close(true)
    .footer(footer)
    .on_closed(move |reason, window, cx| on_closed(reason, window, cx))
}

#[allow(clippy::too_many_arguments)]
fn render_sheet_body(
    sess: &ImportSession,
    active_playset_name: Option<&str>,
    vehicle_names: &BTreeMap<String, String>,
    sight_scope_input: &Entity<TextFieldState>,
    scroll: &ScrollHandle,
    callbacks: &ImportSheetCallbacks,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let kind_label = mod_kind_label(sess.kind);
    let all_selected = !sess.variants.is_empty() && sess.selected_ids.len() == sess.variants.len();

    let mut content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(14.))
        .px(px(20.))
        .py(px(12.))
        // Package header summary
        .child(
            div()
                .w_full()
                .p(px(14.))
                .rounded(px(14.))
                .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    Text::title_medium(sess.plan.display_name.clone())
                        .color(ColorRole::OnSurface)
                        .wrap(),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(8.))
                        .child(tonal_pill(
                            &kind_label,
                            ColorRole::PrimaryContainer,
                            ColorRole::OnPrimaryContainer,
                            false,
                            window,
                            cx,
                        ))
                        .child(tonal_pill(
                            &rust_i18n::t!("import.files_count", count = sess.plan.total_files),
                            ColorRole::SurfaceContainerHigh,
                            ColorRole::OnSurfaceVariant,
                            true,
                            window,
                            cx,
                        ))
                        .child(tonal_pill(
                            &format_bytes(sess.plan.total_bytes),
                            ColorRole::SurfaceContainerHigh,
                            ColorRole::OnSurfaceVariant,
                            true,
                            window,
                            cx,
                        )),
                ),
        );

    // Warnings (only real warnings from SniffResult)
    for (idx, warning) in sess.plan.warnings.iter().enumerate() {
        let (tone, msg) = format_warning(warning);
        content = content.child(
            Banner::new(SharedString::from(format!("import-warn-{idx}")), msg)
                .tone(tone)
                .icon(symbol_icon(Symbol::WARNING)),
        );
    }

    // Variant list header + optional Select All button
    let section_title = if sess.mutually_exclusive {
        rust_i18n::t!("import.select_variant_single").into_owned()
    } else {
        rust_i18n::t!("import.select_variant_multi").into_owned()
    };

    let on_toggle_all = Rc::clone(&callbacks.on_toggle_all);
    let mut variant_header = div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(Text::title_small(section_title).color(ColorRole::OnSurface));
    if !sess.mutually_exclusive && sess.variants.len() > 1 {
        let toggle_label = if all_selected {
            rust_i18n::t!("import.deselect_all").into_owned()
        } else {
            rust_i18n::t!("import.select_all").into_owned()
        };
        variant_header = variant_header.child(
            Button::text("import-toggle-all", toggle_label)
                .size(ControlSize::ExtraSmall)
                .on_activate(move |window, cx| on_toggle_all(window, cx)),
        );
    }
    content = content.child(variant_header);

    // Variants
    let mut variants_col = div().w_full().flex().flex_col().gap(px(8.));
    for variant in &sess.variants {
        let selected = sess.selected_ids.contains(&variant.id);
        let row_bg = if selected {
            role_color(ColorRole::SecondaryContainer, window, cx).opacity(0.55)
        } else {
            role_color(ColorRole::SurfaceContainerLow, window, cx)
        };
        let border_col = if selected {
            role_color(ColorRole::Primary, window, cx)
        } else {
            role_color(ColorRole::OutlineVariant, window, cx).opacity(0.6)
        };

        let id_for_row = variant.id.clone();
        let on_row = Rc::clone(&callbacks.on_toggle_variant);
        let id_for_ctrl = variant.id.clone();
        let on_ctrl = Rc::clone(&callbacks.on_toggle_variant);

        let control = if sess.mutually_exclusive {
            Radio::new(
                SharedString::from(format!("import-radio-{}", variant.id)),
                variant.label.clone(),
            )
            .show_label(false)
            .selected(selected)
            .on_select(move |window, cx| on_ctrl(id_for_ctrl.clone(), window, cx))
            .into_any_element()
        } else {
            Checkbox::new(
                SharedString::from(format!("import-check-{}", variant.id)),
                variant.label.clone(),
                CheckboxState::from(selected),
            )
            .show_label(false)
            .on_change(move |_, window, cx| on_ctrl(id_for_ctrl.clone(), window, cx))
            .into_any_element()
        };

        let meta_line = match format_variant_metadata(&variant.metadata, vehicle_names) {
            Some(summary) => format!("{summary} · {}", format_bytes(variant.byte_size)),
            None => format_bytes(variant.byte_size),
        };

        variants_col = variants_col.child(
            div()
                .id(SharedString::from(format!("import-var-row-{}", variant.id)))
                .w_full()
                .p(px(12.))
                .rounded(px(12.))
                .bg(row_bg)
                .border_1()
                .border_color(border_col)
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(10.))
                .on_click(move |_, window, cx| on_row(id_for_row.clone(), window, cx))
                .child(control)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(
                            Text::title_small(variant.label.clone())
                                .color(ColorRole::OnSurface)
                                .truncate_to_container(),
                        )
                        .child(
                            Text::label_medium(meta_line)
                                .monospace(true)
                                .color(ColorRole::OnSurfaceVariant)
                                .truncate_to_container(),
                        ),
                ),
        );
    }
    content = content.child(variants_col);

    // Sight target scope controls (only for ModKind::Sight)
    if sess.kind == ModKind::Sight {
        if sess.sight_has_usersights_structure {
            const MAX_PREVIEW_TARGETS: usize = 8;
            let mut pills = div().w_full().flex().items_center().flex_wrap().gap(px(6.));
            for target in sess.sight_vehicle_targets.iter().take(MAX_PREVIEW_TARGETS) {
                let label = localized_vehicle_name(vehicle_names, target);
                pills = pills.child(tonal_pill(
                    &label,
                    ColorRole::SecondaryContainer,
                    ColorRole::OnSecondaryContainer,
                    false,
                    window,
                    cx,
                ));
            }
            if sess.sight_vehicle_targets.len() > MAX_PREVIEW_TARGETS {
                let extra = sess.sight_vehicle_targets.len() - MAX_PREVIEW_TARGETS;
                pills = pills.child(tonal_pill(
                    &format!("+{extra}"),
                    ColorRole::SurfaceContainerHigh,
                    ColorRole::OnSurfaceVariant,
                    true,
                    window,
                    cx,
                ));
            }
            content = content.child(Divider::horizontal()).child(
                div()
                    .id("import-sight-preserved-layout")
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        Text::title_small(
                            rust_i18n::t!("import.sight_preserved_layout_label").into_owned(),
                        )
                        .color(ColorRole::OnSurface),
                    )
                    .child(pills),
            );
        } else {
            let on_all = Rc::clone(&callbacks.on_set_sight_scope_all);
            let on_custom = Rc::clone(&callbacks.on_set_sight_scope_all);
            let on_auto_match = Rc::clone(&callbacks.on_toggle_auto_match_exp_class);
            content = content.child(Divider::horizontal()).child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        Text::title_small(rust_i18n::t!("import.sight_scope_label").into_owned())
                            .color(ColorRole::OnSurface),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(
                                Chip::filter(
                                    "import-sight-all",
                                    rust_i18n::t!("import.sight_scope_all").into_owned(),
                                )
                                .tonal(true)
                                .selected(sess.sight_scope_all_tanks)
                                .on_change(move |_, window, cx| on_all(true, window, cx)),
                            )
                            .child(
                                Chip::filter(
                                    "import-sight-custom",
                                    rust_i18n::t!("import.sight_scope_custom").into_owned(),
                                )
                                .tonal(true)
                                .selected(!sess.sight_scope_all_tanks)
                                .on_change(move |_, window, cx| on_custom(false, window, cx)),
                            ),
                    )
                    .when(
                        sess.sight_scope_all_tanks && sess.sight_missing_match_exp_class,
                        |col| {
                            col.child(
                                Checkbox::new(
                                    "import-sight-auto-match",
                                    rust_i18n::t!("import.sight_auto_add_match").into_owned(),
                                    CheckboxState::from(sess.auto_add_match_exp_class),
                                )
                                .on_change(
                                    move |state, window, cx| {
                                        on_auto_match(state.is_checked(), window, cx);
                                    },
                                ),
                            )
                        },
                    )
                    .when(!sess.sight_scope_all_tanks, |col| {
                        col.child(
                            TextField::outlined(
                                "import-sight-vehicles-input",
                                rust_i18n::t!("import.sight_scope_custom").into_owned(),
                                sight_scope_input,
                            )
                            .placeholder(
                                rust_i18n::t!("import.sight_scope_placeholder").into_owned(),
                            )
                            .clearable(true),
                        )
                    }),
            );
        }
    }

    // Extra localization option for unreferenced CSVs
    if sess.has_unreferenced_loc_csvs() {
        let on_unref = Rc::clone(&callbacks.on_toggle_unreferenced);
        content = content.child(
            Checkbox::new(
                "import-include-unref-csv",
                rust_i18n::t!("import.include_unreferenced_csvs").into_owned(),
                CheckboxState::from(sess.include_unreferenced_csvs),
            )
            .on_change(move |state, window, cx| on_unref(state.is_checked(), window, cx)),
        );
    }

    // Auto-enable in active playset (when not in Vanilla)
    if let Some(ps_name) = active_playset_name {
        let on_enable = Rc::clone(&callbacks.on_toggle_enable);
        content = content.child(Divider::horizontal()).child(
            Checkbox::new(
                "import-enable-in-playset",
                rust_i18n::t!("import.enable_in_playset", name = ps_name).into_owned(),
                CheckboxState::from(sess.enable_in_playset),
            )
            .on_change(move |state, window, cx| on_enable(state.is_checked(), window, cx)),
        );
    }

    div()
        .relative()
        .size_full()
        .child(
            div()
                .id("import-sheet-scroll")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .child(content),
        )
        .child(Scrollbar::vertical("import-sheet-scrollbar", scroll))
}

/// Human-readable localized label for a [`ModKind`].
pub fn mod_kind_label(kind: ModKind) -> String {
    match kind {
        ModKind::Skin => rust_i18n::t!("home.stats.skins_title").into_owned(),
        ModKind::Sound => rust_i18n::t!("home.stats.sounds_title").into_owned(),
        ModKind::Sight => rust_i18n::t!("home.stats.sights_title").into_owned(),
        ModKind::Localization => rust_i18n::t!("home.stats.loc_title").into_owned(),
        ModKind::Hangar => rust_i18n::t!("home.stats.hangars_title").into_owned(),
        ModKind::Mission => rust_i18n::t!("home.stats.missions_title").into_owned(),
    }
}

/// Formats a [`SniffWarning`] into `(SemanticTone, String)`.
fn format_warning(warning: &SniffWarning) -> (SemanticTone, String) {
    match warning {
        SniffWarning::StrippedExecutables { files } => (
            SemanticTone::Warning,
            rust_i18n::t!("import.warning.stripped_exe", files = files.join(", ")).into_owned(),
        ),
        SniffWarning::MissingSkinTextures {
            variant_id,
            missing,
        } => (
            SemanticTone::Warning,
            rust_i18n::t!(
                "import.warning.missing_textures",
                variant = variant_id,
                count = missing.len()
            )
            .into_owned(),
        ),
        SniffWarning::SightMissingMatchExpClass { .. } => (
            SemanticTone::Warning,
            rust_i18n::t!("import.warning.sight_missing_match").into_owned(),
        ),
        SniffWarning::UnreferencedLocCsvs { files } => (
            SemanticTone::Info,
            rust_i18n::t!("import.warning.unreferenced_csv", count = files.len()).into_owned(),
        ),
        SniffWarning::UnwrappedNestedArchive { inner_archive } => (
            SemanticTone::Info,
            rust_i18n::t!("import.warning.nested_archive", name = inner_archive).into_owned(),
        ),
    }
}

/// Formats real variant metadata into a concise, zero-fabrication summary line.
fn format_variant_metadata(
    meta: &VariantMetadata,
    vehicle_names: &BTreeMap<String, String>,
) -> Option<String> {
    match meta {
        VariantMetadata::Skin { vehicle_ids, .. } => (!vehicle_ids.is_empty()).then(|| {
            vehicle_ids
                .iter()
                .map(|vid| localized_vehicle_name(vehicle_names, vid))
                .collect::<Vec<_>>()
                .join(", ")
        }),
        VariantMetadata::Sound { .. } => None,
        VariantMetadata::Sight { blk_files, .. } => {
            (blk_files.len() == 1).then(|| blk_files[0].clone())
        }
        VariantMetadata::Localization { paradigm, .. } => Some(loc_paradigm_label(*paradigm)),
        VariantMetadata::Hangar { entry_blk, .. } => Some(entry_blk.clone()),
        VariantMetadata::Mission { mission_blks, .. } => {
            (mission_blks.len() == 1).then(|| mission_blks[0].clone())
        }
    }
}

/// Localized label for a real [`LocParadigm`].
pub fn loc_paradigm_label(paradigm: LocParadigm) -> String {
    match paradigm {
        LocParadigm::ModularBlkOverlay => {
            rust_i18n::t!("manage.loc.paradigm.modular_blk").into_owned()
        }
        LocParadigm::FullCsvReplacement => {
            rust_i18n::t!("manage.loc.paradigm.full_csv").into_owned()
        }
        LocParadigm::MultiVariantCsv => {
            rust_i18n::t!("manage.loc.paradigm.multi_variant").into_owned()
        }
        LocParadigm::PackJsonBundle => rust_i18n::t!("manage.loc.paradigm.pack_json").into_owned(),
        LocParadigm::CustomOverlay => rust_i18n::t!("manage.loc.paradigm.custom").into_owned(),
    }
}
