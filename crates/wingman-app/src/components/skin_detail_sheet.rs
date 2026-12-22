//! Floating Material 3 Skin Detail `SideSheet` (`SheetEdge::End`, `SheetMode::Modal`,
//! `SheetPlacement::Docked`) scoped to [`crate::features::manage::ManageView`].
//!
//! Displays concise on-disk skin controls without file list clutter:
//! - Shared prev/next item cycling, favorite star, inline enable toggle, and adaptive preview pane
//!   (with one-click DDS texture fallback generation)
//! - Universal display name editor (automatically updates the human-readable `UserSkins/` folder)
//! - Byte size and `.tga` count summary pills
//! - Clickable localized vehicle pills resolved from local `lang/units.csv` (clicking filters the
//!   Skins list to that vehicle)
//! - Missing texture notice & lossless one-click `.tga` ↔ `.dds` extension mismatch repair
//! - Custom tags & optional source URL metadata

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Entity, InteractiveElement, IntoElement, ParentElement, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_material::theme::ColorRole;
use gpui_material::{
    Banner, Button, ControlSize, DialogCloseReason, DialogState, Scrollbar, SemanticTone, Sheet,
    SheetEdge, SheetMode, SheetPlacement, Text, TextField, TextFieldState,
};
use gpui_material_symbols::Symbol;
use wingman_core::{AppSnapshot, ModKind, SkinDetails, SkinOrphanCleanReport, SkinViewItem};
use wingman_editor::{
    CodeEditor, EditorLanguage, EditorState, create_editor_state, editor_is_dirty,
};

use crate::components::detail_meta::{
    DetailMetaCallbacks, DetailMetaState, render_detail_footer, render_detail_header_bar,
    render_detail_preview_pane, render_detail_tags_and_source,
};
use crate::components::{
    DETAIL_RENAME_ROW_HEIGHT_PX, TOOLBAR_CONTROL_HEIGHT_PX, render_toolbar_search_field, tonal_pill,
};
use crate::icons::symbol_icon;
use crate::store::{
    AppCore, StoreResult, format_bytes, localized_vehicle_name, lock_and_run_for_manage,
};
use crate::theme::role_color;

const MAX_CLONE_VEHICLE_RESULTS: usize = 8;

/// Active Skin Detail inspection/edit session owned locally by `ManageView`.
#[derive(Debug, Clone)]
pub struct SkinDetailSession {
    /// Library ID of the inspected skin.
    pub skin_id: String,
    /// Current display name of the skin.
    pub display_name: String,
    /// On-disk byte size of the managed skin directory.
    pub byte_size: u64,
    /// Localized vehicle names resolved dynamically from `<WT_ROOT>/lang/units.csv`.
    pub vehicle_display_names: Vec<String>,
    /// Authoritative on-disk inspection details (DDS headers, mismatches, missing textures).
    pub details: SkinDetails,
    /// `true` while a display-name rename is in flight.
    pub renaming: bool,
    /// `true` while a `.blk` extension repair, orphan cleanup, or vehicle clone is in flight.
    pub saving: bool,
    /// `true` when the embedded `.blk` code editor card is open.
    pub blk_editor_open: bool,
    /// `true` while reading `.blk` text from disk for the embedded editor.
    pub blk_editor_loading: bool,
    /// `true` while saving `.blk` text to disk from the embedded editor.
    pub blk_editor_saving: bool,
    /// Optional inline validation or I/O error from `.blk` read/save.
    pub blk_editor_error: Option<SharedString>,
    /// Relative `.blk` path currently open in the embedded editor.
    pub blk_editor_rel: Option<String>,
    /// Original `.blk` text loaded into the embedded editor (for dirty detection).
    pub blk_editor_original: String,
    /// `true` when the compact "Clone to vehicle" search picker is expanded.
    pub clone_picker_open: bool,
}

impl SkinDetailSession {
    /// Builds a detail session from a [`SkinViewItem`] and freshly inspected [`SkinDetails`].
    pub fn from_item(item: &SkinViewItem, details: SkinDetails) -> Self {
        Self {
            skin_id: item.record.id.clone(),
            display_name: item.record.display_name.clone(),
            byte_size: item.record.byte_size,
            vehicle_display_names: item.vehicle_display_names.clone(),
            details,
            renaming: false,
            saving: false,
            blk_editor_open: false,
            blk_editor_loading: false,
            blk_editor_saving: false,
            blk_editor_error: None,
            blk_editor_rel: None,
            blk_editor_original: String::new(),
            clone_picker_open: false,
        }
    }

    /// Returns the primary `.blk` relative path for editing or cloning, if any.
    #[must_use]
    pub fn primary_blk_rel(&self) -> Option<&str> {
        self.blk_editor_rel
            .as_deref()
            .or_else(|| self.details.blk_files.first().map(String::as_str))
    }
}

/// Action callback taking no payload.
pub type SkinDetailActionFn = Rc<dyn Fn(&mut Window, &mut App)>;
/// Callback invoked when the user clicks a localized vehicle pill to filter the Skins list.
pub type SkinFilterVehicleFn = Rc<dyn Fn(String, &mut Window, &mut App)>;
/// Callback invoked when the skin detail sheet closes.
pub type SkinDetailClosedFn = Rc<dyn Fn(DialogCloseReason, &mut Window, &mut App)>;
/// Callback invoked to open a specific skin `.blk` file in the embedded editor.
pub type SkinBlkOpenFn = Rc<dyn Fn(String, &mut Window, &mut App)>;
/// Callback invoked to save edited `.blk` text `(blk_rel, content)`.
pub type SkinBlkSaveFn = Rc<dyn Fn(String, String, &mut Window, &mut App)>;
/// Callback invoked to clone `(source_blk_rel, target_vehicle_id)` via `clone_skin_for_vehicle`.
pub type SkinCloneVehicleFn = Rc<dyn Fn(String, String, &mut Window, &mut App)>;

/// Optional extended data and callbacks for [`render_skin_detail_sheet_ext`], keeping
/// [`render_skin_detail_sheet`] and [`SkinDetailCallbacks`] backwards-compatible.
#[derive(Clone, Default)]
pub struct SkinDetailExtensions<'a> {
    /// Localized vehicle name map (`vehicle_id -> localized_name`) for "Clone to vehicle".
    pub vehicle_names: Option<&'a BTreeMap<String, String>>,
    /// Embedded `wingman_editor::CodeEditor` state for `.blk` editing when open.
    pub blk_editor_state: Option<&'a Entity<EditorState>>,
    /// Search input state for the compact "Clone to vehicle" picker.
    pub clone_search_input: Option<&'a Entity<TextFieldState>>,
    /// Runs one-click cleanup via `WingmanCore::clean_skin_orphan_textures`.
    pub on_clean_orphan_textures: Option<SkinDetailActionFn>,
    /// Opens the embedded `.blk` editor for `blk_rel` (`read_mod_blk_text`).
    pub on_open_blk_editor: Option<SkinBlkOpenFn>,
    /// Saves edited `.blk` text (`save_mod_blk_text`).
    pub on_save_blk_editor: Option<SkinBlkSaveFn>,
    /// Closes the embedded `.blk` editor card.
    pub on_close_blk_editor: Option<SkinDetailActionFn>,
    /// Toggles the compact "Clone to vehicle" picker open/closed.
    pub on_toggle_clone_picker: Option<SkinDetailActionFn>,
    /// Clones `source_blk_rel` to `target_vehicle_id` via `WingmanCore::clone_skin_for_vehicle`.
    pub on_clone_to_vehicle: Option<SkinCloneVehicleFn>,
}

/// Creates a configured [`EditorState`] (`EditorLanguage::Blk`) for editing a skin `.blk` file.
pub fn create_skin_blk_editor_state(
    content: impl Into<String>,
    readonly: bool,
    window: &mut Window,
    cx: &mut App,
) -> Entity<EditorState> {
    create_editor_state(EditorLanguage::Blk, content, readonly, window, cx)
}

/// Runs [`wingman_core::WingmanCore::clean_skin_orphan_textures`] on a background thread and
/// returns refreshed active + manage snapshots for `AppStore::apply_snapshots`.
pub fn clean_skin_orphan_textures_on_core(
    core: &Arc<Mutex<AppCore>>,
    manage_playset_id: Option<String>,
    skin_id: &str,
) -> (StoreResult<SkinOrphanCleanReport>, AppSnapshot, AppSnapshot) {
    lock_and_run_for_manage(core, manage_playset_id, |c| {
        c.clean_skin_orphan_textures(skin_id).map_err(Box::new)
    })
}

/// Runs [`wingman_core::WingmanCore::clone_skin_for_vehicle`] on a background thread and returns
/// refreshed active + manage snapshots for `AppStore::apply_snapshots`.
pub fn clone_skin_for_vehicle_on_core(
    core: &Arc<Mutex<AppCore>>,
    manage_playset_id: Option<String>,
    skin_id: &str,
    source_blk_rel: &str,
    target_vehicle_id: &str,
) -> (StoreResult<String>, AppSnapshot, AppSnapshot) {
    lock_and_run_for_manage(core, manage_playset_id, |c| {
        c.clone_skin_for_vehicle(skin_id, source_blk_rel, target_vehicle_id)
            .map_err(Box::new)
    })
}

/// Reads decoded `.blk` text for a managed skin via [`wingman_core::WingmanCore::read_mod_blk_text`].
pub fn read_skin_blk_text_on_core(
    core: &Arc<Mutex<AppCore>>,
    skin_id: &str,
    blk_rel: &str,
) -> StoreResult<String> {
    let guard = core.lock().expect("WingmanCore mutex poisoned");
    guard
        .read_mod_blk_text(ModKind::Skin, skin_id, blk_rel)
        .map_err(Box::new)
}

/// Validates and saves `.blk` text for a managed skin via
/// [`wingman_core::WingmanCore::save_mod_blk_text`], returning refreshed active + manage snapshots.
pub fn save_skin_blk_text_on_core(
    core: &Arc<Mutex<AppCore>>,
    manage_playset_id: Option<String>,
    skin_id: &str,
    blk_rel: &str,
    content: &str,
) -> (StoreResult<()>, AppSnapshot, AppSnapshot) {
    lock_and_run_for_manage(core, manage_playset_id, |c| {
        c.save_mod_blk_text(ModKind::Skin, skin_id, blk_rel, content)
            .map_err(Box::new)
    })
}

/// Callbacks wired from `ManageView` into the Skin Detail `SideSheet`.
#[derive(Clone)]
pub struct SkinDetailCallbacks {
    /// Shared metadata, navigation, preview, tags, and source URL callbacks.
    pub meta: DetailMetaCallbacks,
    /// Commits the edited display name (and updates the `UserSkins/` deploy folder name).
    pub on_rename: SkinDetailActionFn,
    /// Runs lossless one-click `.tga` ↔ `.dds` extension repair on the skin's `.blk` manifest(s).
    pub on_fix_extensions: SkinDetailActionFn,
    /// Closes the sheet and filters the Skins list to the clicked vehicle label.
    pub on_filter_vehicle: SkinFilterVehicleFn,
    /// Reveals the managed skin directory in the OS file explorer.
    pub on_reveal: SkinDetailActionFn,
    /// Closes the detail sheet explicitly.
    pub on_close: SkinDetailActionFn,
    /// Invoked after the sheet finishes closing by any reason.
    pub on_closed: SkinDetailClosedFn,
}

/// Renders the floating detached Skin Detail `SideSheet`.
#[allow(clippy::too_many_arguments)]
pub fn render_skin_detail_sheet(
    sheet_state: &Entity<DialogState>,
    session: Option<&SkinDetailSession>,
    meta: Option<&DetailMetaState>,
    is_locked: bool,
    rename_input: &Entity<TextFieldState>,
    tag_input: &Entity<TextFieldState>,
    url_input: &Entity<TextFieldState>,
    scroll: &ScrollHandle,
    callbacks: SkinDetailCallbacks,
    window: &Window,
    cx: &App,
) -> Sheet {
    render_skin_detail_sheet_ext(
        sheet_state,
        session,
        meta,
        is_locked,
        rename_input,
        tag_input,
        url_input,
        scroll,
        callbacks,
        SkinDetailExtensions::default(),
        window,
        cx,
    )
}

/// Renders the floating detached Skin Detail `SideSheet` with extended diagnostics (missing
/// mipmaps, orphan texture cleanup), embedded `.blk` code editing, and "Clone to vehicle".
#[allow(clippy::too_many_arguments)]
pub fn render_skin_detail_sheet_ext(
    sheet_state: &Entity<DialogState>,
    session: Option<&SkinDetailSession>,
    meta: Option<&DetailMetaState>,
    is_locked: bool,
    rename_input: &Entity<TextFieldState>,
    tag_input: &Entity<TextFieldState>,
    url_input: &Entity<TextFieldState>,
    scroll: &ScrollHandle,
    callbacks: SkinDetailCallbacks,
    ext: SkinDetailExtensions<'_>,
    window: &Window,
    cx: &App,
) -> Sheet {
    let body = if let (Some(sess), Some(meta_state)) = (session, meta) {
        render_body(
            sess,
            meta_state,
            is_locked,
            rename_input,
            tag_input,
            url_input,
            scroll,
            &callbacks,
            &ext,
            window,
            cx,
        )
        .into_any_element()
    } else {
        div().into_any_element()
    };

    let saving = session.is_some_and(|s| s.saving || s.renaming || s.blk_editor_saving)
        || meta.is_some_and(|m| m.preview_busy || m.meta_busy);
    let on_reveal = Rc::clone(&callbacks.on_reveal);
    let on_open_url = Rc::clone(&callbacks.meta.on_open_url);
    let on_close = Rc::clone(&callbacks.on_close);
    let on_closed = Rc::clone(&callbacks.on_closed);

    let footer = render_detail_footer(
        "skin-detail",
        meta.and_then(|m| m.source_url.as_deref()),
        saving,
        on_reveal,
        on_open_url,
        on_close,
    );

    Sheet::new(
        "wingman-skin-detail-sheet",
        sheet_state,
        rust_i18n::t!("manage.skin_detail.title").into_owned(),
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
fn render_body(
    sess: &SkinDetailSession,
    meta: &DetailMetaState,
    is_locked: bool,
    rename_input: &Entity<TextFieldState>,
    tag_input: &Entity<TextFieldState>,
    url_input: &Entity<TextFieldState>,
    scroll: &ScrollHandle,
    callbacks: &SkinDetailCallbacks,
    ext: &SkinDetailExtensions<'_>,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let draft_name = rename_input.read(cx).value().trim().to_owned();
    let can_rename = !is_locked
        && !sess.renaming
        && !sess.saving
        && !draft_name.is_empty()
        && draft_name != sess.display_name;

    let on_rename = Rc::clone(&callbacks.on_rename);

    let mut content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(14.))
        .py(px(8.))
        .child(render_detail_header_bar(
            "skin-detail",
            meta,
            &callbacks.meta,
            window,
            cx,
        ))
        .child(render_detail_preview_pane(
            "skin-detail-preview",
            meta,
            true,
            &callbacks.meta,
            window,
            cx,
        ));

    // Inline display-name rename row, size/TGA pills & read-only deployed UserSkins folder name
    content = content.child(
        div()
            .w_full()
            .p(px(14.))
            .rounded(px(14.))
            .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div().flex_1().min_w_0().child(
                            TextField::outlined(
                                "skin-detail-rename-input",
                                rust_i18n::t!("manage.rename_label").into_owned(),
                                rename_input,
                            )
                            .min_height(px(DETAIL_RENAME_ROW_HEIGHT_PX))
                            .clearable(false),
                        ),
                    )
                    .child(
                        Button::tonal(
                            "skin-detail-rename-save",
                            rust_i18n::t!("manage.rename_save_btn").into_owned(),
                        )
                        .size(ControlSize::Small)
                        .height(px(DETAIL_RENAME_ROW_HEIGHT_PX))
                        .disabled(!can_rename)
                        .loading(sess.renaming)
                        .on_activate(move |window, cx| on_rename(window, cx)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(tonal_pill(
                        &format_bytes(sess.byte_size),
                        ColorRole::SurfaceContainerHigh,
                        ColorRole::OnSurfaceVariant,
                        true,
                        window,
                        cx,
                    ))
                    .when(sess.details.tga_texture_count > 0, |row| {
                        row.child(tonal_pill(
                            &rust_i18n::t!(
                                "manage.skin_detail.tga_count",
                                count = sess.details.tga_texture_count
                            ),
                            ColorRole::SurfaceContainerHigh,
                            ColorRole::OnSurfaceVariant,
                            true,
                            window,
                            cx,
                        ))
                    })
                    .when_some(
                        sess.primary_blk_rel()
                            .map(str::to_owned)
                            .zip(ext.on_open_blk_editor.clone()),
                        |row, (blk_rel, on_open_blk)| {
                            row.child(
                                Button::outlined(
                                    "skin-detail-edit-blk",
                                    rust_i18n::t!("manage.skin_detail.edit_blk_btn").into_owned(),
                                )
                                .size(ControlSize::ExtraSmall)
                                .leading_icon(symbol_icon(Symbol::CODE))
                                .disabled(sess.blk_editor_loading || sess.blk_editor_saving)
                                .loading(sess.blk_editor_loading)
                                .on_activate(move |window, cx| {
                                    on_open_blk(blk_rel.clone(), window, cx);
                                }),
                            )
                        },
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        Text::label_medium(
                            rust_i18n::t!("manage.skin_detail.deploy_folder_label").into_owned(),
                        )
                        .color(ColorRole::OnSurfaceVariant),
                    )
                    .child(
                        div().w_full().min_w_0().child(
                            Text::label_medium(format!(
                                "UserSkins/{}",
                                sess.details.deploy_folder_name
                            ))
                            .id("skin-detail-deploy-folder")
                            .monospace(true)
                            .color(ColorRole::OnSurface)
                            .truncate_to_container(),
                        ),
                    ),
            ),
    );

    // Embedded `wingman_editor::CodeEditor` (`EditorLanguage::Blk`) card when open
    if sess.blk_editor_open
        && let Some(editor_state) = ext.blk_editor_state
    {
        content = content.child(render_skin_blk_editor_card(
            sess,
            editor_state,
            is_locked,
            ext,
            window,
            cx,
        ));
    }

    // `.tga` <-> `.dds` extension mismatch detector & lossless one-click repair
    if !sess.details.extension_mismatches.is_empty() {
        let on_fix = Rc::clone(&callbacks.on_fix_extensions);
        content = content
            .child(
                Banner::new(
                    "skin-detail-mismatch-banner",
                    rust_i18n::t!(
                        "manage.skin_detail.mismatch_banner",
                        count = sess.details.extension_mismatches.len()
                    )
                    .into_owned(),
                )
                .tone(SemanticTone::Warning)
                .icon(symbol_icon(Symbol::BUILD)),
            )
            .child(
                Button::filled(
                    "skin-detail-fix-ext",
                    rust_i18n::t!("manage.skin_detail.fix_mismatch_btn").into_owned(),
                )
                .size(ControlSize::Small)
                .disabled(is_locked || sess.saving)
                .loading(sess.saving)
                .on_activate(move |window, cx| on_fix(window, cx)),
            );
    }

    // Missing textures warning banner (without file list clutter)
    if !sess.details.missing_textures.is_empty() {
        content = content.child(
            Banner::new(
                "skin-detail-missing-banner",
                rust_i18n::t!(
                    "manage.skin_detail.missing_banner",
                    count = sess.details.missing_textures.len()
                )
                .into_owned(),
            )
            .tone(SemanticTone::Warning)
            .icon(symbol_icon(Symbol::WARNING)),
        );
    }

    // Missing DDS mipmaps warning (ONLY when non-empty)
    if !sess.details.missing_mipmap_textures.is_empty() {
        content = content.child(
            Banner::new(
                "skin-detail-missing-mipmap-banner",
                rust_i18n::t!(
                    "manage.skin_detail.missing_mipmap_banner",
                    count = sess.details.missing_mipmap_textures.len()
                )
                .into_owned(),
            )
            .tone(SemanticTone::Warning)
            .icon(symbol_icon(Symbol::WARNING)),
        );
    }

    // Unreferenced orphan textures warning + one-click cleanup (ONLY when non-empty)
    if !sess.details.orphan_textures.is_empty() {
        content = content.child(
            Banner::new(
                "skin-detail-orphan-banner",
                rust_i18n::t!(
                    "manage.skin_detail.orphan_banner",
                    count = sess.details.orphan_textures.len(),
                    size = format_bytes(sess.details.orphan_bytes)
                )
                .into_owned(),
            )
            .tone(SemanticTone::Warning)
            .icon(symbol_icon(Symbol::DELETE_SWEEP)),
        );
        if let Some(on_clean) = ext.on_clean_orphan_textures.clone() {
            content = content.child(
                Button::tonal(
                    "skin-detail-clean-orphans",
                    rust_i18n::t!("manage.skin_detail.clean_orphans_btn").into_owned(),
                )
                .size(ControlSize::Small)
                .leading_icon(symbol_icon(Symbol::DELETE_SWEEP))
                .disabled(is_locked || sess.saving)
                .loading(sess.saving)
                .on_activate(move |window, cx| on_clean(window, cx)),
            );
        }
    }

    // Clickable vehicle pills: clicking closes the sheet and filters the Skins list to that vehicle
    let vehicle_labels: Vec<String> = if !sess.vehicle_display_names.is_empty() {
        sess.vehicle_display_names.clone()
    } else {
        sess.details.vehicle_ids.clone()
    };
    if !vehicle_labels.is_empty() {
        let pill_bg = role_color(ColorRole::PrimaryContainer, window, cx);
        let pill_fg = role_color(ColorRole::OnPrimaryContainer, window, cx);
        let pill_hover_bg = role_color(ColorRole::Primary, window, cx).opacity(0.22);

        let mut pills = div().w_full().flex().items_center().flex_wrap().gap(px(6.));
        for (idx, display) in vehicle_labels.iter().enumerate() {
            let on_filter = Rc::clone(&callbacks.on_filter_vehicle);
            let label = display.clone();
            pills = pills.child(
                gpui_base::Button::new(SharedString::from(format!("skin-detail-vehicle-{idx}")))
                    .role(Role::Button)
                    .accessibility_label(label.clone())
                    .px(px(10.))
                    .py(px(4.))
                    .rounded_full()
                    .bg(pill_bg)
                    .text_color(pill_fg)
                    .flex_shrink_0()
                    .cursor_pointer()
                    .hover(move |s| s.bg(pill_hover_bg))
                    .on_click(move |_, window, cx| on_filter(label.clone(), window, cx))
                    .child(Text::label_medium(display.clone()).color_override(pill_fg)),
            );
        }
        content = content.child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            Text::title_small(
                                rust_i18n::t!("manage.skin_detail.vehicles_title").into_owned(),
                            )
                            .color(ColorRole::OnSurface),
                        )
                        .when_some(
                            (!sess.details.blk_files.is_empty())
                                .then(|| ext.on_toggle_clone_picker.clone())
                                .flatten()
                                .filter(|_| ext.on_clone_to_vehicle.is_some()),
                            |row, on_toggle_clone| {
                                row.child(
                                    Button::text(
                                        "skin-detail-clone-toggle",
                                        rust_i18n::t!("manage.skin_detail.clone_vehicle_btn")
                                            .into_owned(),
                                    )
                                    .size(ControlSize::ExtraSmall)
                                    .leading_icon(symbol_icon(Symbol::CONTENT_COPY))
                                    .disabled(is_locked || sess.saving)
                                    .on_activate(move |window, cx| on_toggle_clone(window, cx)),
                                )
                            },
                        ),
                )
                .child(pills),
        );
    } else if !sess.details.blk_files.is_empty()
        && let Some(on_toggle_clone) = ext.on_toggle_clone_picker.clone()
        && ext.on_clone_to_vehicle.is_some()
    {
        content = content.child(
            div().w_full().flex().justify_start().child(
                Button::tonal(
                    "skin-detail-clone-toggle",
                    rust_i18n::t!("manage.skin_detail.clone_vehicle_btn").into_owned(),
                )
                .size(ControlSize::Small)
                .leading_icon(symbol_icon(Symbol::CONTENT_COPY))
                .disabled(is_locked || sess.saving)
                .on_activate(move |window, cx| on_toggle_clone(window, cx)),
            ),
        );
    }

    // Compact "Clone to vehicle" search picker when expanded
    if sess.clone_picker_open
        && let (Some(source_blk), Some(search_input), Some(vehicle_names), Some(on_clone)) = (
            sess.primary_blk_rel(),
            ext.clone_search_input,
            ext.vehicle_names,
            ext.on_clone_to_vehicle.clone(),
        )
    {
        content = content.child(render_skin_clone_picker(
            sess,
            source_blk,
            search_input,
            vehicle_names,
            is_locked,
            on_clone,
            window,
            cx,
        ));
    }

    // Shared custom tags & optional source URL section
    content = content.child(render_detail_tags_and_source(
        "skin-detail",
        meta,
        tag_input,
        url_input,
        &callbacks.meta,
        window,
        cx,
    ));

    div()
        .relative()
        .size_full()
        .child(
            div()
                .id("skin-detail-sheet-scroll")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .child(content),
        )
        .child(Scrollbar::vertical("skin-detail-sheet-scrollbar", scroll))
}

fn render_skin_blk_editor_card(
    sess: &SkinDetailSession,
    editor_state: &Entity<EditorState>,
    is_locked: bool,
    ext: &SkinDetailExtensions<'_>,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let active_blk = sess.primary_blk_rel().unwrap_or_default().to_owned();
    let display_name = active_blk
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(&active_blk)
        .to_owned();
    let is_dirty = editor_is_dirty(editor_state, &sess.blk_editor_original, cx);
    let can_save = !is_locked
        && !sess.blk_editor_saving
        && !sess.blk_editor_loading
        && is_dirty
        && ext.on_save_blk_editor.is_some();

    let editor_for_save = editor_state.clone();
    let blk_rel_save = active_blk.clone();
    let on_save = ext.on_save_blk_editor.clone();
    let on_close = ext.on_close_blk_editor.clone();

    div()
        .id("skin-detail-blk-editor-card")
        .w_full()
        .p(px(12.))
        .rounded(px(14.))
        .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
        .border_1()
        .border_color(role_color(ColorRole::OutlineVariant, window, cx))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div().flex_1().min_w_0().child(
                        Text::label_medium(display_name)
                            .monospace(true)
                            .color(ColorRole::OnSurface)
                            .truncate_to_container(),
                    ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .when_some(on_save, |row, cb| {
                            row.child(
                                Button::filled(
                                    "skin-detail-blk-save",
                                    rust_i18n::t!("manage.skin_detail.blk_save_btn").into_owned(),
                                )
                                .size(ControlSize::ExtraSmall)
                                .disabled(!can_save)
                                .loading(sess.blk_editor_saving)
                                .on_activate(move |window, cx| {
                                    let text = editor_for_save.read(cx).value().to_string();
                                    cb(blk_rel_save.clone(), text, window, cx);
                                }),
                            )
                        })
                        .when_some(on_close, |row, cb| {
                            row.child(
                                Button::text(
                                    "skin-detail-blk-close",
                                    rust_i18n::t!("manage.skin_detail.blk_close_btn").into_owned(),
                                )
                                .size(ControlSize::ExtraSmall)
                                .disabled(sess.blk_editor_saving)
                                .on_activate(move |window, cx| cb(window, cx)),
                            )
                        }),
                ),
        )
        .when(
            sess.details.blk_files.len() > 1 && ext.on_open_blk_editor.is_some(),
            |card| {
                let mut pills = div().w_full().flex().items_center().flex_wrap().gap(px(4.));
                let active_bg = role_color(ColorRole::SecondaryContainer, window, cx);
                let active_fg = role_color(ColorRole::OnSecondaryContainer, window, cx);
                let idle_bg = role_color(ColorRole::SurfaceContainerHigh, window, cx);
                let idle_fg = role_color(ColorRole::OnSurfaceVariant, window, cx);
                for (idx, blk) in sess.details.blk_files.iter().enumerate() {
                    let selected = blk == &active_blk;
                    let base = blk.rsplit(['/', '\\']).next().unwrap_or(blk).to_owned();
                    let blk_click = blk.clone();
                    let on_open = ext.on_open_blk_editor.clone();
                    let disabled = sess.blk_editor_loading || sess.blk_editor_saving;
                    pills = pills.child(
                        gpui_base::Button::new(SharedString::from(format!(
                            "skin-detail-blk-tab-{idx}"
                        )))
                        .role(Role::Button)
                        .accessibility_label(base.clone())
                        .disabled(disabled)
                        .px(px(8.))
                        .py(px(3.))
                        .rounded_full()
                        .bg(if selected { active_bg } else { idle_bg })
                        .when(!disabled, |b| {
                            b.cursor_pointer().on_click(move |_, window, cx| {
                                if let Some(cb) = &on_open {
                                    cb(blk_click.clone(), window, cx);
                                }
                            })
                        })
                        .child(
                            Text::label_small(base)
                                .monospace(true)
                                .color_override(if selected { active_fg } else { idle_fg }),
                        ),
                    );
                }
                card.child(pills)
            },
        )
        .when_some(sess.blk_editor_error.clone(), |card, err| {
            card.child(
                Banner::new("skin-detail-blk-error", err)
                    .tone(SemanticTone::Danger)
                    .icon(symbol_icon(Symbol::ERROR)),
            )
        })
        .child(
            div().w_full().h(px(260.)).child(
                CodeEditor::new("skin-detail-blk-editor", editor_state)
                    .bordered(true)
                    .show_gutter(true)
                    .readonly(is_locked || sess.blk_editor_saving),
            ),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_skin_clone_picker(
    sess: &SkinDetailSession,
    source_blk_rel: &str,
    search_input: &Entity<TextFieldState>,
    vehicle_names: &BTreeMap<String, String>,
    is_locked: bool,
    on_clone: SkinCloneVehicleFn,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let query = search_input.read(cx).value().trim().to_owned();
    let candidates = search_clone_target_vehicles(&sess.details.vehicle_ids, vehicle_names, &query);
    let fg = role_color(ColorRole::OnSurface, window, cx);
    let muted = role_color(ColorRole::OnSurfaceVariant, window, cx);
    let hover_bg = role_color(ColorRole::SecondaryContainer, window, cx);
    let hover_fg = role_color(ColorRole::OnSecondaryContainer, window, cx);
    let disabled = is_locked || sess.saving;

    let mut card = div()
        .id("skin-detail-clone-picker")
        .w_full()
        .p(px(12.))
        .rounded(px(14.))
        .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
        .border_1()
        .border_color(role_color(ColorRole::OutlineVariant, window, cx))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(render_toolbar_search_field(
            "skin-detail-clone-search",
            "skin-detail-clone-search-clear",
            rust_i18n::t!("manage.skin_detail.clone_vehicle_btn").into_owned(),
            rust_i18n::t!("manage.skin_detail.clone_search_placeholder").into_owned(),
            search_input,
            TOOLBAR_CONTROL_HEIGHT_PX,
            None,
            window,
            cx,
        ));

    if !query.is_empty() {
        let mut results = div().w_full().flex().flex_col().gap(px(2.));
        if candidates.is_empty() {
            results = results.child(
                div().px(px(8.)).py(px(6.)).child(
                    Text::body_medium(
                        rust_i18n::t!("manage.skin_detail.clone_empty").into_owned(),
                    )
                    .color(ColorRole::OnSurfaceVariant),
                ),
            );
        } else {
            for (vehicle_id, display_name) in candidates {
                let src = source_blk_rel.to_owned();
                let vid = vehicle_id.clone();
                let cb = Rc::clone(&on_clone);
                results = results.child(
                    gpui_base::Button::new(SharedString::from(format!(
                        "skin-clone-option-{vehicle_id}"
                    )))
                    .role(Role::Button)
                    .accessibility_label(display_name.clone())
                    .disabled(disabled)
                    .w_full()
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .text_color(fg)
                    .when(!disabled, |b| {
                        b.cursor_pointer()
                            .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                            .on_click(move |_, window, cx| {
                                cb(src.clone(), vid.clone(), window, cx);
                            })
                    })
                    .child(
                        div().flex_1().min_w_0().child(
                            Text::body_medium(display_name)
                                .color_override(fg)
                                .truncate_to_container(),
                        ),
                    )
                    .child(
                        symbol_icon(Symbol::CONTENT_COPY)
                            .size(px(15.))
                            .color_override(muted),
                    ),
                );
            }
        }
        card = card.child(results);
    }

    card
}

/// Searches `vehicle_names` for candidate vehicles to clone a skin `.blk` onto, excluding vehicles
/// already present in `existing_vehicle_ids`.
pub fn search_clone_target_vehicles(
    existing_vehicle_ids: &[String],
    vehicle_names: &BTreeMap<String, String>,
    query: &str,
) -> Vec<(String, String)> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(str::to_lowercase)
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.is_empty() {
        return Vec::new();
    }

    let existing: BTreeSet<String> = existing_vehicle_ids
        .iter()
        .map(|v| v.to_ascii_lowercase())
        .collect();

    let mut scored: Vec<(u8, String, String)> = Vec::new();
    for vehicle_id in vehicle_names.keys() {
        let id_lower = vehicle_id.to_ascii_lowercase();
        if existing.contains(&id_lower) {
            continue;
        }
        let display = localized_vehicle_name(vehicle_names, vehicle_id);
        let display_lower = display.to_lowercase();
        if !tokens
            .iter()
            .all(|tok| display_lower.contains(tok) || id_lower.contains(tok))
        {
            continue;
        }
        let first = &tokens[0];
        let rank = if display_lower == *first || id_lower == *first {
            0
        } else if display_lower.starts_with(first) {
            1
        } else if id_lower.starts_with(first) {
            2
        } else {
            3
        };
        scored.push((rank, vehicle_id.clone(), display));
    }

    // Allow cloning to an explicit raw vehicle ID when not present in `units.csv`
    let trimmed = query.trim();
    if !trimmed.contains(char::is_whitespace)
        && !existing.contains(&trimmed.to_ascii_lowercase())
        && !scored.iter().any(|(_, id, _)| id.eq_ignore_ascii_case(trimmed))
    {
        scored.push((3, trimmed.to_owned(), trimmed.to_owned()));
    }

    scored.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.2.to_lowercase().cmp(&b.2.to_lowercase()))
            .then_with(|| a.1.cmp(&b.1))
    });
    scored
        .into_iter()
        .take(MAX_CLONE_VEHICLE_RESULTS)
        .map(|(_, id, display)| (id, display))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_clone_target_vehicles_excludes_existing_and_ranks_exact_first() {
        let mut names = BTreeMap::new();
        names.insert("us_m1a2_abrams".to_owned(), "M1A2 Abrams".to_owned());
        names.insert("us_m1a2_sep".to_owned(), "M1A2 SEP".to_owned());
        names.insert("ussr_t_80bvm".to_owned(), "T-80BVM".to_owned());

        let existing = vec!["us_m1a2_abrams".to_owned()];
        let results = search_clone_target_vehicles(&existing, &names, "m1a2");
        assert_eq!(results[0].0, "us_m1a2_sep");
        assert!(results.iter().all(|(id, _)| id != "us_m1a2_abrams"));
    }
}
