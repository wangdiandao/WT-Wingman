//! Sniffing & Import Confirmation SideSheet (`Sheet` with `SheetEdge::End`, `SheetMode::Modal`,
//! `SheetPlacement::Detached`).

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Entity, InteractiveElement, IntoElement, ParentElement, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_base::TestSupportExt as _;
use gpui_material::theme::ColorRole;
use gpui_material::{
    Banner, Button, Checkbox, CheckboxState, Chip, ControlSize, DialogCloseReason, DialogState,
    Divider, Radio, Scrollbar, SemanticTone, Sheet, SheetEdge, SheetMode, SheetPlacement, Text,
    TextField, TextFieldState,
};
use gpui_material_symbols::Symbol;
use wingman_core::{
    DuplicateMatchReason, ExistingModMatch, ImportVariant, LocParadigm, ModKind, SightScope,
    SniffOutcome, SniffResult, SniffWarning, VariantMetadata,
};

use crate::components::detail_meta::render_compact_mode_switcher;
use crate::components::preview_pane::{
    PreviewActionFn, PreviewPaneCallbacks, PreviewPaneLabels, PreviewPaneProps, PreviewSource,
    render_preview_pane,
};
use crate::components::sight_canvas::{
    SIGHT_CANVAS_HEIGHT_PX, SightCanvasLabels, SightCanvasProps, SightCanvasState,
    SightCanvasStateChangeFn, render_sight_canvas,
};
use crate::components::tonal_pill;
use crate::icons::symbol_icon;
use crate::store::{format_bytes, localized_vehicle_name};
use crate::theme::role_color;

/// Active pre-import preview tab when a sight package supplies both parsed reticle geometry and a
/// bundled screenshot image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImportPreviewMode {
    /// Live native GPUI sight reticle canvas.
    #[default]
    Reticle,
    /// Bundled screenshot/cover image extracted from the package.
    Screenshot,
}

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
    /// Local interactive state for the pre-import live sight reticle canvas.
    pub sight_canvas_state: SightCanvasState,
    /// Active preview mode when both sight geometry and a bundled screenshot are available.
    pub preview_mode: ImportPreviewMode,
    /// Optional existing library mod ID to update/replace in place (`None` = import as new).
    pub replace_existing_id: Option<String>,
    /// Cached shared buffer of `plan.preview_bytes` so renders never re-clone raw image bytes.
    preview_image_bytes: Option<Arc<Vec<u8>>>,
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
        if let Some(VariantMetadata::Sight {
            suggested_scope,
            has_usersights_structure,
            vehicle_targets,
            missing_match_exp_class,
            ..
        }) = variants.iter().find_map(|v| match &v.metadata {
            m @ VariantMetadata::Sight { .. } => Some(m),
            _ => None,
        }) {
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

        let preview_image_bytes = plan
            .preview_bytes
            .as_ref()
            .map(|bytes| Arc::new(bytes.clone()));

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
            sight_canvas_state: SightCanvasState::default(),
            preview_mode: ImportPreviewMode::Reticle,
            replace_existing_id: None,
            preview_image_bytes,
            committing: false,
        })
    }

    /// Returns `true` when `variants` span more than one distinct [`ModKind`].
    pub fn is_mixed_category(&self) -> bool {
        let Some(first) = self.variants.first().map(|v| v.kind) else {
            return false;
        };
        self.variants.iter().any(|v| v.kind != first)
    }

    /// Returns distinct [`ModKind`] categories present across `variants` in canonical UI order.
    pub fn distinct_kinds(&self) -> Vec<ModKind> {
        let mut kinds = Vec::new();
        for kind in CANONICAL_MOD_KINDS {
            if self.variants.iter().any(|v| v.kind == kind) {
                kinds.push(kind);
            }
        }
        if kinds.is_empty() {
            kinds.push(self.kind);
        }
        kinds
    }

    /// Returns `true` when any variant in this session is a [`ModKind::Sight`].
    pub fn has_sight_variant(&self) -> bool {
        self.kind == ModKind::Sight || self.variants.iter().any(|v| v.kind == ModKind::Sight)
    }

    /// Returns existing library matches for the currently selected single variant, falling back
    /// to `plan.existing_matches` when the variant does not carry per-variant matches.
    pub fn active_single_variant_matches(&self) -> &[ExistingModMatch] {
        if self.selected_ids.len() != 1 {
            return &[];
        }
        let selected_id = self.selected_ids.iter().next().map(String::as_str);
        if let Some(var) = selected_id.and_then(|id| self.variants.iter().find(|v| v.id == id))
            && !var.existing_matches.is_empty()
        {
            return &var.existing_matches;
        }
        &self.plan.existing_matches
    }

    /// Toggles or selects a variant ID according to `mutually_exclusive`.
    pub fn toggle_variant(&mut self, id: &str) {
        if self.mutually_exclusive {
            self.selected_ids.clear();
            self.selected_ids.insert(id.to_owned());
        } else if !self.selected_ids.remove(id) {
            self.selected_ids.insert(id.to_owned());
        }
        self.prune_replace_existing_id();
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
        self.prune_replace_existing_id();
    }

    fn prune_replace_existing_id(&mut self) {
        let Some(ref target_id) = self.replace_existing_id else {
            return;
        };
        let still_valid = self
            .active_single_variant_matches()
            .iter()
            .any(|m| m.mod_id == *target_id);
        if !still_valid {
            self.replace_existing_id = None;
        }
    }

    /// Sets the target existing mod ID for in-place replacement (`None` = import as new).
    ///
    /// Automatically clears to `None` when the selected variant count is not `1`.
    pub fn set_replace_existing_id(&mut self, id: Option<String>) {
        self.replace_existing_id = if self.selected_ids.len() == 1 {
            id
        } else {
            None
        };
    }

    /// Returns the effective `replace_existing_id` to pass to `CommitImportOptions` (only active
    /// when exactly one variant is selected).
    pub fn effective_replace_existing_id(&self) -> Option<String> {
        if self.selected_ids.len() == 1 {
            self.replace_existing_id.clone()
        } else {
            None
        }
    }

    /// Returns an in-memory [`PreviewSource`] for bundled pre-import image bytes, if present.
    pub fn preview_source(&self) -> Option<PreviewSource> {
        self.preview_image_bytes
            .as_ref()
            .map(|bytes| PreviewSource::Bytes(Arc::clone(bytes)))
    }

    /// Returns `true` when this sight import provides both live reticle geometry and a bundled
    /// screenshot image.
    pub const fn has_dual_preview(&self) -> bool {
        matches!(self.kind, ModKind::Sight)
            && self.plan.preview_sight_geometry.is_some()
            && self.preview_image_bytes.is_some()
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
        if !self.has_sight_variant() || self.sight_has_usersights_structure {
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
    pub fn should_auto_add_match_exp_class(&self) -> bool {
        self.has_sight_variant()
            && !self.sight_has_usersights_structure
            && self.sight_scope_all_tanks
            && self.auto_add_match_exp_class
    }
}

/// Canonical display order for grouping multi-category bundles and scan reports.
pub const CANONICAL_MOD_KINDS: [ModKind; 6] = [
    ModKind::Skin,
    ModKind::Sound,
    ModKind::Sight,
    ModKind::Hangar,
    ModKind::Mission,
    ModKind::Localization,
];

/// Returns `true` when a `SniffOutcome::Ready` package should open the confirmation SideSheet
/// instead of committing silently (multiple variants, mixed-category bundles, security/missing-asset
/// warnings, existing library matches on the plan or any variant, or bare sights lacking
/// `matchExpClass`).
pub fn needs_confirmation_sheet(plan: &SniffResult) -> bool {
    let SniffOutcome::Ready { kind, variants, .. } = &plan.outcome else {
        return false;
    };
    if variants.len() > 1 {
        return true;
    }
    if variants.iter().any(|v| v.kind != *kind) {
        return true;
    }
    if !plan.warnings.is_empty() {
        return true;
    }
    if !plan.existing_matches.is_empty() {
        return true;
    }
    if variants.iter().any(|v| !v.existing_matches.is_empty()) {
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
/// Callback taking an optional string identifier (`None` = import as new, `Some(id)` = replace).
pub type SheetOptionIdFn = Rc<dyn Fn(Option<String>, &mut Window, &mut App)>;
/// Callback taking a boolean state change.
pub type SheetBoolFn = Rc<dyn Fn(bool, &mut Window, &mut App)>;
/// Callback switching between Reticle and Screenshot pre-import preview modes.
pub type SheetPreviewModeFn = Rc<dyn Fn(ImportPreviewMode, &mut Window, &mut App)>;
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
    /// Update pre-import live sight canvas view state (day/night, illumination).
    pub on_sight_canvas_state_change: SightCanvasStateChangeFn,
    /// Switch pre-import preview mode when both sight reticle and screenshot exist.
    pub on_set_preview_mode: SheetPreviewModeFn,
    /// Optional callback to open the bundled pre-import image in a full-window Lightbox.
    pub on_open_preview_lightbox: Option<PreviewActionFn>,
    /// Select whether to import as new (`None`) or update & replace an existing mod (`Some(id)`).
    pub on_set_replace_existing: SheetOptionIdFn,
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
    let is_replacing = session
        .and_then(ImportSession::effective_replace_existing_id)
        .is_some();
    let confirm_label = if is_replacing {
        rust_i18n::t!("import_playset.confirm_replace_btn").into_owned()
    } else if selected_count > 1 {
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
    .extent(px(432.))
    .max_width(px(448.))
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
    let distinct_kinds = sess.distinct_kinds();
    let is_mixed = sess.is_mixed_category();
    let all_selected = !sess.variants.is_empty() && sess.selected_ids.len() == sess.variants.len();

    let mut content = div().w_full().flex().flex_col().gap(px(14.)).py(px(8.));

    // Pre-import visual preview (live Sight Canvas reticle and/or bundled preview image)
    let sight_geom = (sess.kind == ModKind::Sight)
        .then_some(sess.plan.preview_sight_geometry.as_ref())
        .flatten();
    let preview_source = sess.preview_source();
    if sight_geom.is_some() || preview_source.is_some() {
        let mut preview_block = div()
            .id("import-preview-section")
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.));

        if sight_geom.is_some() && preview_source.is_some() {
            let on_screenshot = Rc::clone(&callbacks.on_set_preview_mode);
            let on_reticle = Rc::clone(&callbacks.on_set_preview_mode);
            preview_block = preview_block.child(render_compact_mode_switcher(
                "import-preview-mode-toggle",
                "import-preview-mode-screenshot",
                rust_i18n::t!("import_playset.preview_mode_screenshot").into_owned(),
                "import-preview-mode-reticle",
                rust_i18n::t!("import_playset.preview_mode_reticle").into_owned(),
                sess.preview_mode == ImportPreviewMode::Reticle,
                Rc::new(move |window, cx| {
                    on_screenshot(ImportPreviewMode::Screenshot, window, cx);
                }),
                Rc::new(move |window, cx| {
                    on_reticle(ImportPreviewMode::Reticle, window, cx);
                }),
                window,
                cx,
            ));
        }

        let show_reticle = sight_geom.is_some()
            && (preview_source.is_none() || sess.preview_mode == ImportPreviewMode::Reticle);
        if show_reticle && let Some(geom) = sight_geom {
            let mut props =
                SightCanvasProps::new("import-sight-preview", geom, sess.sight_canvas_state, &[]);
            props.height_px = SIGHT_CANVAS_HEIGHT_PX;
            props.labels = localized_sight_canvas_labels();
            preview_block = preview_block.child(render_sight_canvas(
                props,
                Some(Rc::clone(&callbacks.on_sight_canvas_state_change)),
                window,
                cx,
            ));
        } else if let Some(source) = preview_source {
            let mut props = PreviewPaneProps::new("import-cover-preview", Some(source));
            props.allow_edit = false;
            props.labels = localized_import_preview_labels();
            let pane_callbacks = PreviewPaneCallbacks {
                on_open_lightbox: callbacks.on_open_preview_lightbox.clone(),
                ..PreviewPaneCallbacks::default()
            };
            preview_block =
                preview_block.child(render_preview_pane(&props, pane_callbacks, window, cx));
        }

        content = content.child(preview_block.test_support());
    }

    // Package header summary
    content = content.child(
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
            .child({
                let mut pills = div().flex().items_center().flex_wrap().gap(px(8.));
                for k in &distinct_kinds {
                    pills = pills.child(tonal_pill(
                        &mod_kind_label(*k),
                        ColorRole::PrimaryContainer,
                        ColorRole::OnPrimaryContainer,
                        false,
                        window,
                        cx,
                    ));
                }
                pills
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
                    ))
            }),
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

    // Variants (grouped by ModKind when this package is a mixed-category bundle)
    let mut variants_col = div().w_full().flex().flex_col().gap(px(8.));
    if is_mixed {
        for group_kind in &distinct_kinds {
            let group_variants: Vec<&ImportVariant> = sess
                .variants
                .iter()
                .filter(|v| v.kind == *group_kind)
                .collect();
            if group_variants.is_empty() {
                continue;
            }
            variants_col = variants_col.child(
                div()
                    .w_full()
                    .pt(px(4.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        Text::label_large(format!(
                            "{} ({})",
                            mod_kind_label(*group_kind),
                            group_variants.len()
                        ))
                        .color(ColorRole::OnSurfaceVariant),
                    ),
            );
            for variant in group_variants {
                variants_col = variants_col.child(render_variant_row(
                    sess,
                    variant,
                    vehicle_names,
                    callbacks,
                    window,
                    cx,
                ));
            }
        }
    } else {
        for variant in &sess.variants {
            variants_col = variants_col.child(render_variant_row(
                sess,
                variant,
                vehicle_names,
                callbacks,
                window,
                cx,
            ));
        }
    }
    content = content.child(variants_col);

    // Duplicate / existing library match update & replacement choices (single-variant selection)
    let active_matches = sess.active_single_variant_matches();
    if !active_matches.is_empty() && sess.selected_ids.len() == 1 {
        let import_new_selected = sess.replace_existing_id.is_none();
        let on_new_row = Rc::clone(&callbacks.on_set_replace_existing);
        let on_new_radio = Rc::clone(&callbacks.on_set_replace_existing);
        let new_label = rust_i18n::t!("import_playset.import_as_new").into_owned();
        let new_bg = if import_new_selected {
            role_color(ColorRole::SecondaryContainer, window, cx).opacity(0.55)
        } else {
            role_color(ColorRole::SurfaceContainerLow, window, cx)
        };
        let new_border = if import_new_selected {
            role_color(ColorRole::Primary, window, cx)
        } else {
            role_color(ColorRole::OutlineVariant, window, cx).opacity(0.6)
        };

        let mut matches_col = div()
            .id("import-existing-matches-section")
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        symbol_icon(Symbol::REFRESH)
                            .size(px(16.))
                            .color_override(role_color(ColorRole::Primary, window, cx)),
                    )
                    .child(
                        Text::title_small(
                            rust_i18n::t!("import_playset.existing_match_title").into_owned(),
                        )
                        .color(ColorRole::OnSurface),
                    ),
            )
            .child(
                div()
                    .id("import-replace-none")
                    .w_full()
                    .p(px(11.))
                    .rounded(px(12.))
                    .bg(new_bg)
                    .border_1()
                    .border_color(new_border)
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .on_click(move |_, window, cx| on_new_row(None, window, cx))
                    .child(
                        Radio::new("import-replace-radio-none", new_label.clone())
                            .show_label(false)
                            .selected(import_new_selected)
                            .on_select(move |window, cx| on_new_radio(None, window, cx)),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            Text::title_small(new_label)
                                .color(ColorRole::OnSurface)
                                .truncate_to_container(),
                        ),
                    )
                    .test_support(),
            );

        for existing in active_matches {
            let selected = sess.replace_existing_id.as_deref() == Some(existing.mod_id.as_str());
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
            let option_label = rust_i18n::t!(
                "import_playset.replace_existing_option",
                name = existing.display_name
            )
            .into_owned();
            let reason_label = format_match_reason(&existing.reason);
            let id_for_row = existing.mod_id.clone();
            let id_for_radio = existing.mod_id.clone();
            let on_row = Rc::clone(&callbacks.on_set_replace_existing);
            let on_radio = Rc::clone(&callbacks.on_set_replace_existing);

            matches_col = matches_col.child(
                div()
                    .id(SharedString::from(format!(
                        "import-replace-row-{}",
                        existing.mod_id
                    )))
                    .w_full()
                    .p(px(11.))
                    .rounded(px(12.))
                    .bg(row_bg)
                    .border_1()
                    .border_color(border_col)
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .on_click(move |_, window, cx| {
                        on_row(Some(id_for_row.clone()), window, cx);
                    })
                    .child(
                        Radio::new(
                            SharedString::from(format!("import-replace-radio-{}", existing.mod_id)),
                            option_label.clone(),
                        )
                        .show_label(false)
                        .selected(selected)
                        .on_select(move |window, cx| {
                            on_radio(Some(id_for_radio.clone()), window, cx);
                        }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div().flex_1().min_w_0().child(
                                    Text::title_small(option_label)
                                        .color(ColorRole::OnSurface)
                                        .truncate_to_container(),
                                ),
                            )
                            .child(tonal_pill(
                                &reason_label,
                                if selected {
                                    ColorRole::PrimaryContainer
                                } else {
                                    ColorRole::SurfaceContainerHigh
                                },
                                if selected {
                                    ColorRole::OnPrimaryContainer
                                } else {
                                    ColorRole::OnSurfaceVariant
                                },
                                matches!(
                                    existing.reason,
                                    DuplicateMatchReason::HighBankOverlap { .. }
                                ),
                                window,
                                cx,
                            )),
                    )
                    .test_support(),
            );
        }

        content = content
            .child(Divider::horizontal())
            .child(matches_col.test_support());
    }

    // Sight target scope controls (only when a Sight variant is present)
    if sess.has_sight_variant() {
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

fn render_variant_row(
    sess: &ImportSession,
    variant: &ImportVariant,
    vehicle_names: &BTreeMap<String, String>,
    callbacks: &ImportSheetCallbacks,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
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

    let dup_badge = variant.existing_matches.first().map(|m| {
        let is_identical = matches!(m.reason, DuplicateMatchReason::IdenticalContent);
        tonal_pill(
            &format_match_reason(&m.reason),
            if is_identical {
                ColorRole::TertiaryContainer
            } else {
                ColorRole::SurfaceContainerHigh
            },
            if is_identical {
                ColorRole::OnTertiaryContainer
            } else {
                ColorRole::OnSurfaceVariant
            },
            matches!(m.reason, DuplicateMatchReason::HighBankOverlap { .. }),
            window,
            cx,
        )
    });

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
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .child(
                            div().flex_1().min_w_0().child(
                                Text::title_small(variant.label.clone())
                                    .color(ColorRole::OnSurface)
                                    .truncate_to_container(),
                            ),
                        )
                        .when_some(dup_badge, |row, badge| row.child(badge)),
                )
                .child(
                    Text::label_medium(meta_line)
                        .monospace(true)
                        .color(ColorRole::OnSurfaceVariant)
                        .truncate_to_container(),
                ),
        )
        .test_support()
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
        SniffWarning::SkinTextureExtensionMismatch {
            variant_id,
            mismatched,
        } => (
            SemanticTone::Warning,
            rust_i18n::t!(
                "import.warning.skin_ext_mismatch",
                variant = variant_id,
                count = mismatched.len()
            )
            .into_owned(),
        ),
        SniffWarning::BinaryBlkSkipped { files } => (
            SemanticTone::Warning,
            rust_i18n::t!("import.warning.binary_blk", count = files.len()).into_owned(),
        ),
        SniffWarning::InvalidBankFiles { files } => (
            SemanticTone::Warning,
            rust_i18n::t!("import.warning.invalid_bank", count = files.len()).into_owned(),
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

/// Formats a [`DuplicateMatchReason`] into a concise localized pill label.
pub fn format_match_reason(reason: &DuplicateMatchReason) -> String {
    match reason {
        DuplicateMatchReason::IdenticalContent => {
            rust_i18n::t!("import_playset.match_reason.identical_content").into_owned()
        }
        DuplicateMatchReason::SameDisplayName => {
            rust_i18n::t!("import_playset.match_reason.same_name").into_owned()
        }
        DuplicateMatchReason::SameDeployFolder => {
            rust_i18n::t!("import_playset.match_reason.same_folder").into_owned()
        }
        DuplicateMatchReason::SameVehicleAndSimilarName => {
            rust_i18n::t!("import_playset.match_reason.same_vehicle").into_owned()
        }
        DuplicateMatchReason::SameHangarEntryBlk => {
            rust_i18n::t!("import_playset.match_reason.same_hangar").into_owned()
        }
        DuplicateMatchReason::HighBankOverlap {
            shared_banks,
            total_incoming_banks,
        } => rust_i18n::t!(
            "import_playset.match_reason.bank_overlap",
            shared = shared_banks,
            total = total_incoming_banks
        )
        .into_owned(),
        DuplicateMatchReason::SameMissionBlk => {
            rust_i18n::t!("import_playset.match_reason.same_mission").into_owned()
        }
        DuplicateMatchReason::SameSightBlk => {
            rust_i18n::t!("import_playset.match_reason.same_sight").into_owned()
        }
    }
}

/// Builds localized labels for the read-only pre-import preview pane and Lightbox.
pub fn localized_import_preview_labels() -> PreviewPaneLabels {
    PreviewPaneLabels {
        open_lightbox: rust_i18n::t!("import_playset.preview_open_lightbox")
            .into_owned()
            .into(),
        close_lightbox: rust_i18n::t!("import_playset.preview_close_lightbox")
            .into_owned()
            .into(),
        ..PreviewPaneLabels::default()
    }
}

fn localized_sight_canvas_labels() -> SightCanvasLabels {
    SightCanvasLabels {
        switch_to_night: rust_i18n::t!("import_playset.sight_switch_to_night")
            .into_owned()
            .into(),
        switch_to_day: rust_i18n::t!("import_playset.sight_switch_to_day")
            .into_owned()
            .into(),
        toggle_illumination: rust_i18n::t!("import_playset.sight_toggle_illum")
            .into_owned()
            .into(),
        prev_blk: rust_i18n::t!("import_playset.sight_prev_blk")
            .into_owned()
            .into(),
        next_blk: rust_i18n::t!("import_playset.sight_next_blk")
            .into_owned()
            .into(),
        ..SightCanvasLabels::default()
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
