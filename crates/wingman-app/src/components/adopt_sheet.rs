//! Two-stage Local Surface Adoption confirmation SideSheet (`Sheet` with `SheetEdge::End`,
//! `SheetMode::Modal`, `SheetPlacement::Docked`, `432px` width).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Entity, InteractiveElement, IntoElement, ParentElement, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_base::TestSupportExt as _;
use gpui_material::theme::ColorRole;
use gpui_material::{
    Button, Checkbox, CheckboxState, ControlSize, DialogState, Divider, Scrollbar, Sheet,
    SheetEdge, SheetMode, SheetPlacement, Text,
};
use gpui_material_symbols::Symbol;
use wingman_core::{
    AdoptCandidate, AdoptCandidateMetadata, AdoptSkipReason, AdoptWarning, DuplicateMatchReason,
    LocalScanReport, ModKind,
};

use crate::components::import_sheet::{
    CANONICAL_MOD_KINDS, SheetActionFn, SheetBoolFn, SheetClosedFn, SheetIdFn, format_match_reason,
    mod_kind_label,
};
use crate::components::tonal_pill;
use crate::icons::symbol_icon;
use crate::store::{format_bytes, localized_vehicle_name};
use crate::theme::role_color;

/// Active two-stage local adoption session rendered inside the docked M3 `SideSheet`.
#[derive(Debug, Clone)]
pub struct AdoptSession {
    /// Complete read-only Stage 1 scan report from `WingmanCore::scan_local_surfaces`.
    pub report: LocalScanReport,
    /// Currently selected candidate IDs.
    pub selected_ids: BTreeSet<String>,
    /// Optional toggle to enable adopted mods in the currently edited/active playset.
    pub enable_in_playset: bool,
    /// Whether the collapsible skipped-items list is expanded.
    pub show_skipped: bool,
    /// `true` while Stage 2 (`commit_adopt_candidates`) is running off-thread.
    pub committing: bool,
}

impl AdoptSession {
    /// Initializes an [`AdoptSession`] from a [`LocalScanReport`], pre-selecting every candidate
    /// marked `selected_by_default`.
    pub fn from_report(report: LocalScanReport) -> Self {
        let selected_ids: BTreeSet<String> = report.default_selected_ids().into_iter().collect();
        Self {
            report,
            selected_ids,
            enable_in_playset: false,
            show_skipped: false,
            committing: false,
        }
    }

    /// Toggles selection of a single candidate ID.
    pub fn toggle_candidate(&mut self, id: &str) {
        if !self.selected_ids.remove(id) {
            self.selected_ids.insert(id.to_owned());
        }
    }

    /// Toggles all candidates on or off.
    pub fn toggle_all(&mut self) {
        if self.all_selected() {
            self.selected_ids.clear();
        } else {
            self.selected_ids = self
                .report
                .candidates
                .iter()
                .map(|c| c.id.clone())
                .collect();
        }
    }

    /// Returns `true` when every discovered candidate is selected.
    pub fn all_selected(&self) -> bool {
        !self.report.candidates.is_empty()
            && self.selected_ids.len() == self.report.candidates.len()
    }

    /// Returns selected candidate IDs in deterministic report order.
    pub fn ordered_selected_ids(&self) -> Vec<String> {
        self.report
            .candidates
            .iter()
            .filter(|c| self.selected_ids.contains(&c.id))
            .map(|c| c.id.clone())
            .collect()
    }

    /// Returns distinct [`ModKind`] categories present in `report.candidates` in canonical order.
    pub fn distinct_kinds(&self) -> Vec<ModKind> {
        CANONICAL_MOD_KINDS
            .into_iter()
            .filter(|k| self.report.candidates.iter().any(|c| c.kind == *k))
            .collect()
    }
}

/// Callbacks wired into the Local Adoption Confirmation SideSheet.
#[derive(Clone)]
pub struct AdoptSheetCallbacks {
    /// Toggle selection of a single candidate ID.
    pub on_toggle_candidate: SheetIdFn,
    /// Toggle select-all across all discovered candidates.
    pub on_toggle_all: SheetActionFn,
    /// Toggle expansion of the skipped items list.
    pub on_toggle_skipped: SheetActionFn,
    /// Toggle enabling adopted mods in the target playset.
    pub on_toggle_enable: SheetBoolFn,
    /// Commit selected candidates into the managed library.
    pub on_confirm: SheetActionFn,
    /// Cancel and close the sheet.
    pub on_cancel: SheetActionFn,
    /// Called when the sheet closes for any reason.
    pub on_closed: SheetClosedFn,
}

/// Renders the docked modal Local Adoption `Sheet` on the end edge (`432px`).
#[allow(clippy::too_many_arguments)]
pub fn render_adopt_sheet(
    sheet_state: &Entity<DialogState>,
    session: Option<&AdoptSession>,
    target_playset_name: Option<&str>,
    enable_toggle_disabled: bool,
    vehicle_names: &BTreeMap<String, String>,
    scroll: &ScrollHandle,
    callbacks: AdoptSheetCallbacks,
    window: &Window,
    cx: &App,
) -> Sheet {
    let body = if let Some(sess) = session {
        render_sheet_body(
            sess,
            target_playset_name,
            enable_toggle_disabled,
            vehicle_names,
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
    let confirm_label = if selected_count > 0 {
        rust_i18n::t!("adopt.confirm_btn_count", count = selected_count).into_owned()
    } else {
        rust_i18n::t!("adopt.confirm_btn").into_owned()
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
                "adopt-sheet-cancel",
                rust_i18n::t!("material.cancel").into_owned(),
            )
            .size(ControlSize::Small)
            .disabled(committing)
            .on_activate(move |window, cx| on_cancel(window, cx)),
        )
        .child(
            Button::filled("adopt-sheet-confirm", confirm_label)
                .size(ControlSize::Small)
                .disabled(selected_count == 0 || committing)
                .loading(committing)
                .on_activate(move |window, cx| on_confirm(window, cx)),
        );

    let on_closed = Rc::clone(&callbacks.on_closed);
    Sheet::new(
        "wingman-adopt-sheet",
        sheet_state,
        rust_i18n::t!("adopt.sheet_title").into_owned(),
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
    sess: &AdoptSession,
    target_playset_name: Option<&str>,
    enable_toggle_disabled: bool,
    vehicle_names: &BTreeMap<String, String>,
    scroll: &ScrollHandle,
    callbacks: &AdoptSheetCallbacks,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let distinct_kinds = sess.distinct_kinds();
    let all_selected = sess.all_selected();
    let candidate_count = sess.report.candidates.len();

    let mut content = div().w_full().flex().flex_col().gap(px(12.)).py(px(8.));

    // Header row: discovered count + Select All / Deselect All
    let on_toggle_all = Rc::clone(&callbacks.on_toggle_all);
    let mut header = div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(
            Text::title_small(
                rust_i18n::t!("adopt.candidates_count", count = candidate_count).into_owned(),
            )
            .color(ColorRole::OnSurface),
        );
    if candidate_count > 1 {
        let toggle_label = if all_selected {
            rust_i18n::t!("import.deselect_all").into_owned()
        } else {
            rust_i18n::t!("import.select_all").into_owned()
        };
        header = header.child(
            Button::text("adopt-toggle-all", toggle_label)
                .size(ControlSize::ExtraSmall)
                .disabled(sess.committing)
                .on_activate(move |window, cx| on_toggle_all(window, cx)),
        );
    }
    content = content.child(header);

    // Candidates grouped by ModKind
    for kind in &distinct_kinds {
        let group: Vec<&AdoptCandidate> = sess.report.candidates_by_kind(*kind);
        if group.is_empty() {
            continue;
        }
        let mut group_col = div().w_full().flex().flex_col().gap(px(8.)).child(
            div()
                .w_full()
                .pt(px(2.))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    Text::label_large(format!("{} ({})", mod_kind_label(*kind), group.len()))
                        .color(ColorRole::OnSurfaceVariant),
                ),
        );
        for cand in group {
            group_col = group_col.child(render_candidate_row(
                sess,
                cand,
                vehicle_names,
                callbacks,
                window,
                cx,
            ));
        }
        content = content.child(group_col);
    }

    // Optional collapsible skipped items summary (only when non-empty)
    if !sess.report.skipped.is_empty() {
        let on_toggle_skipped = Rc::clone(&callbacks.on_toggle_skipped);
        let skipped_count = sess.report.skipped.len();
        let chevron = if sess.show_skipped {
            Symbol::EXPAND_LESS
        } else {
            Symbol::EXPAND_MORE
        };
        let mut skipped_section = div()
            .id("adopt-skipped-section")
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .id("adopt-skipped-toggle")
                    .w_full()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(10.))
                    .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .on_click(move |_, window, cx| on_toggle_skipped(window, cx))
                    .child(
                        Text::label_medium(
                            rust_i18n::t!("adopt.skipped_summary", count = skipped_count)
                                .into_owned(),
                        )
                        .color(ColorRole::OnSurfaceVariant),
                    )
                    .child(
                        symbol_icon(chevron)
                            .size(px(18.))
                            .color_override(role_color(ColorRole::OnSurfaceVariant, window, cx)),
                    )
                    .test_support(),
            );

        if sess.show_skipped {
            let mut list = div()
                .w_full()
                .px(px(10.))
                .py(px(6.))
                .rounded(px(10.))
                .bg(role_color(ColorRole::SurfaceContainerLowest, window, cx))
                .flex()
                .flex_col()
                .gap(px(6.));
            for item in &sess.report.skipped {
                let name = item
                    .path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(str::to_owned)
                    .unwrap_or_else(|| item.path.display().to_string());
                let reason = format_skip_reason(item.reason);
                list = list.child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div().flex_1().min_w_0().child(
                                Text::label_medium(name)
                                    .monospace(true)
                                    .color(ColorRole::OnSurfaceVariant)
                                    .truncate_to_container(),
                            ),
                        )
                        .child(tonal_pill(
                            &reason,
                            ColorRole::SurfaceContainerHigh,
                            ColorRole::OnSurfaceVariant,
                            false,
                            window,
                            cx,
                        )),
                );
            }
            skipped_section = skipped_section.child(list);
        }

        content = content.child(Divider::horizontal()).child(skipped_section);
    }

    // Optional toggle to enable adopted mods in the currently edited/active playset
    let on_enable = Rc::clone(&callbacks.on_toggle_enable);
    let checkbox_label = match target_playset_name {
        Some(ps_name) => rust_i18n::t!("adopt.enable_in_playset", name = ps_name).into_owned(),
        None => rust_i18n::t!("adopt.enable_in_playset_vanilla").into_owned(),
    };
    let checkbox_disabled =
        enable_toggle_disabled || target_playset_name.is_none() || sess.committing;
    let checkbox_checked = !checkbox_disabled && sess.enable_in_playset;
    content = content.child(Divider::horizontal()).child(
        Checkbox::new(
            "adopt-enable-in-playset",
            checkbox_label,
            CheckboxState::from(checkbox_checked),
        )
        .disabled(checkbox_disabled)
        .on_change(move |state, window, cx| on_enable(state.is_checked(), window, cx)),
    );

    div()
        .relative()
        .size_full()
        .child(
            div()
                .id("adopt-sheet-scroll")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .child(content),
        )
        .child(Scrollbar::vertical("adopt-sheet-scrollbar", scroll))
}

fn render_candidate_row(
    sess: &AdoptSession,
    cand: &AdoptCandidate,
    vehicle_names: &BTreeMap<String, String>,
    callbacks: &AdoptSheetCallbacks,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let selected = sess.selected_ids.contains(&cand.id);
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

    let id_for_row = cand.id.clone();
    let on_row = Rc::clone(&callbacks.on_toggle_candidate);
    let id_for_ctrl = cand.id.clone();
    let on_ctrl = Rc::clone(&callbacks.on_toggle_candidate);
    let committing = sess.committing;

    let meta_line = format_candidate_meta(cand, vehicle_names);

    let mut pills: Vec<gpui::AnyElement> = Vec::new();
    if let AdoptCandidateMetadata::Hangar {
        is_active_in_config: true,
        ..
    } = &cand.metadata
    {
        pills.push(
            tonal_pill(
                &rust_i18n::t!("adopt.badge.active_hangar"),
                ColorRole::PrimaryContainer,
                ColorRole::OnPrimaryContainer,
                false,
                window,
                cx,
            )
            .into_any_element(),
        );
    }
    if let Some(first_match) = cand.existing_matches.first() {
        let is_identical = matches!(first_match.reason, DuplicateMatchReason::IdenticalContent);
        pills.push(
            tonal_pill(
                &format_match_reason(&first_match.reason),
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
                matches!(
                    first_match.reason,
                    DuplicateMatchReason::HighBankOverlap { .. }
                ),
                window,
                cx,
            )
            .into_any_element(),
        );
    }
    for warning in &cand.warnings {
        pills.push(
            tonal_pill(
                &format_adopt_warning(warning),
                ColorRole::ErrorContainer,
                ColorRole::OnErrorContainer,
                false,
                window,
                cx,
            )
            .into_any_element(),
        );
    }

    div()
        .id(SharedString::from(format!("adopt-cand-row-{}", cand.id)))
        .w_full()
        .p(px(12.))
        .rounded(px(12.))
        .bg(row_bg)
        .border_1()
        .border_color(border_col)
        .cursor_pointer()
        .flex()
        .items_start()
        .gap(px(10.))
        .on_click(move |_, window, cx| {
            if !committing {
                on_row(id_for_row.clone(), window, cx);
            }
        })
        .child(
            div().pt(px(1.)).child(
                Checkbox::new(
                    SharedString::from(format!("adopt-check-{}", cand.id)),
                    cand.display_name.clone(),
                    CheckboxState::from(selected),
                )
                .show_label(false)
                .disabled(committing)
                .on_change(move |_, window, cx| on_ctrl(id_for_ctrl.clone(), window, cx)),
            ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    Text::title_small(cand.display_name.clone())
                        .color(ColorRole::OnSurface)
                        .truncate_to_container(),
                )
                .child(
                    Text::label_medium(meta_line)
                        .monospace(true)
                        .color(ColorRole::OnSurfaceVariant)
                        .truncate_to_container(),
                )
                .when(!pills.is_empty(), |col| {
                    col.child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(6.))
                            .children(pills),
                    )
                }),
        )
        .test_support()
}

fn format_candidate_meta(
    cand: &AdoptCandidate,
    vehicle_names: &BTreeMap<String, String>,
) -> String {
    let size = format_bytes(cand.byte_size);
    let detail: Option<String> = match &cand.metadata {
        AdoptCandidateMetadata::Skin { vehicle_ids, .. } => (!vehicle_ids.is_empty()).then(|| {
            vehicle_ids
                .iter()
                .map(|vid| localized_vehicle_name(vehicle_names, vid))
                .collect::<Vec<_>>()
                .join(", ")
        }),
        AdoptCandidateMetadata::Sound { bank_files, .. } => {
            Some(rust_i18n::t!("adopt.meta.sound_banks", count = bank_files.len()).into_owned())
        }
        AdoptCandidateMetadata::Sight {
            source_sights_root, ..
        } => extract_sights_surface_label(source_sights_root),
        AdoptCandidateMetadata::Hangar { entry_blk, .. } => Some(entry_blk.clone()),
        AdoptCandidateMetadata::Mission { mission_blks, .. } => {
            (mission_blks.len() == 1).then(|| mission_blks[0].clone())
        }
        AdoptCandidateMetadata::Localization {
            overlay_csv_rel_paths,
            ..
        } => Some(
            rust_i18n::t!(
                "adopt.meta.overlay_files",
                count = overlay_csv_rel_paths.len()
            )
            .into_owned(),
        ),
    };
    match detail {
        Some(d) => format!("{d} · {size}"),
        None => size,
    }
}

/// Extracts a concise UID or legacy surface label from a `UserSights` root path.
fn extract_sights_surface_label(sights_root: &Path) -> Option<String> {
    let components: Vec<String> = sights_root
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    for (idx, part) in components.iter().enumerate() {
        if part.eq_ignore_ascii_case("saves")
            && let Some(uid) = components.get(idx + 1)
            && uid.chars().all(|c| c.is_ascii_digit())
            && !uid.is_empty()
        {
            return Some(rust_i18n::t!("settings.user_sights_uid", uid = uid).into_owned());
        }
    }
    Some(rust_i18n::t!("settings.user_sights_legacy").into_owned())
}

fn format_adopt_warning(warning: &AdoptWarning) -> String {
    match warning {
        AdoptWarning::TemplateSkinFolder => rust_i18n::t!("adopt.warn.template_skin").into_owned(),
        AdoptWarning::MissingSkinTextures { missing } => {
            rust_i18n::t!("adopt.warn.missing_textures", count = missing.len()).into_owned()
        }
        AdoptWarning::InvalidBankFiles { files } => {
            rust_i18n::t!("adopt.warn.invalid_bank", count = files.len()).into_owned()
        }
        AdoptWarning::NestedSoundBankFiles { files } => {
            rust_i18n::t!("adopt.warn.nested_bank", count = files.len()).into_owned()
        }
        AdoptWarning::SightMissingMatchExpClass { .. } => {
            rust_i18n::t!("adopt.warn.sight_no_match").into_owned()
        }
        AdoptWarning::TemplateSightFile => rust_i18n::t!("adopt.warn.template_sight").into_owned(),
        AdoptWarning::BinaryBlkSkipped { files } => {
            rust_i18n::t!("adopt.warn.binary_blk", count = files.len()).into_owned()
        }
    }
}

fn format_skip_reason(reason: AdoptSkipReason) -> String {
    match reason {
        AdoptSkipReason::ManagedByLedger => rust_i18n::t!("adopt.skip.managed").into_owned(),
        AdoptSkipReason::AlreadyInLibrary => rust_i18n::t!("adopt.skip.in_library").into_owned(),
        AdoptSkipReason::OfficialGameFile => rust_i18n::t!("adopt.skip.official").into_owned(),
        AdoptSkipReason::EmptyDirectory => rust_i18n::t!("adopt.skip.empty").into_owned(),
        AdoptSkipReason::InvalidOrUnrecognized => rust_i18n::t!("adopt.skip.invalid").into_owned(),
    }
}
