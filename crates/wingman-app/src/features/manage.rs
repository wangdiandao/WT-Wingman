//! Manage feature view with:
//! - Left-aligned connected pill `ButtonGroup` category switcher (`Skins` / `Audio` / `Sights` / `Text` / `Hangars` / `Missions`)
//! - Right-aligned Playset Dropdown Menu (`Vanilla`, user playsets with trailing delete button, divider, `New Playset`)
//! - Filter chips (`All` / `Enabled` / `Disabled`) and `SplitButton` Import controls (Archives / Folder / Adopt UserSkins)
//! - Strictly real-data-only uniform fixed-height 2-column Material 3 `Card` grids (Skins, Sights, Localization, Hangars, Missions)
//!   and a compact single-column draggable priority list for Sounds.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, Animation, AnimationExt as _, AnyElement, App, AppContext as _, Bounds, Context,
    CursorStyle, ElementId, Entity, FocusHandle, Focusable as _, ImageSource, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, ObjectFit, ParentElement, PathPromptOptions, Pixels,
    Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, StyledImage as _,
    Subscription, UniformListScrollHandle, Window, div, img, px, uniform_list,
};
use gpui_base::TestSupportExt as _;
use gpui_material::theme::{ColorRole, CornerRole, LogicalEdges};
use gpui_material::{
    Banner, Button, ButtonColors, ButtonGroup, ButtonGroupItem, ButtonGroupSelection,
    ButtonGroupWidth, ButtonShape, ButtonVariant, Card, CardColors, Checkbox, CheckboxState, Chip,
    ControlSize, Dialog, DialogState, Divider, EmptyView, IconButton, MenuItem, Scrollbar,
    SemanticTone, SplitButton, Switch, Text, TextField, TextFieldEvent, TextFieldState,
    ToggleButton, Tooltip,
};
use gpui_material_symbols::Symbol;
use wingman_core::{
    AppSnapshot, HangarParamPatch, HangarRecord, HangarViewItem, LocPackDiffPreview, MissionRecord,
    MissionViewItem, ModKind, SightGeometry, SightRecord, SightScope, SightViewItem, SkinViewItem,
    SoundDomainTag, SoundViewItem, classify_bank_domain,
};
use wingman_editor::{EditorLanguage, EditorState, create_editor_state};

use crate::components::detail_meta::{
    DetailMetaCallbacks, DetailMetaState, localized_preview_labels, localized_sight_canvas_labels,
    localized_sound_domain_name,
};
use crate::components::playset_menu::{
    PlaysetMenuActions, PlaysetMenuOptions, render_playset_menu,
};
use crate::components::preview_pane::{
    PreviewLightboxProps, PreviewPaneCallbacks, PreviewSource, read_clipboard_image_bytes,
    render_preview_lightbox, resolve_preview_layout,
};
use crate::components::resource_detail_sheet::{
    ResourceDetailCallbacks, ResourceDetailInputs, ResourceDetailKind, ResourceDetailSession,
    render_resource_detail_sheet,
};
use crate::components::sight_canvas::{
    SightCanvasState, SightLightboxProps, render_sight_lightbox,
};
use crate::components::sight_detail_sheet::{
    SightDetailCallbacks, SightDetailExtensions, SightDetailSession, SightPreviewMode,
    create_sight_blk_editor_state, patch_sight_params_on_core, read_sight_blk_text_on_core,
    render_sight_detail_sheet_ext, save_sight_blk_text_on_core,
};
use crate::components::skin_detail_sheet::{
    SkinDetailCallbacks, SkinDetailExtensions, SkinDetailSession,
    clean_skin_orphan_textures_on_core, create_skin_blk_editor_state, read_skin_blk_text_on_core,
    render_skin_detail_sheet_ext, save_skin_blk_text_on_core, set_skin_deploy_folder_on_core,
};
use crate::components::sound_detail_sheet::{
    SoundDetailCallbacks, SoundDetailSession, render_effective_banks_sheet,
    render_sound_detail_sheet,
};
use crate::components::{
    TOOLBAR_CONTROL_HEIGHT_PX, render_toolbar_search_field, tonal_pill_with_id,
};
use crate::features::localization::{LocToastFn, LocalizationCallbacks, LocalizationView};
use crate::icons::{symbol_icon, symbol_icon_filled};
use crate::store::{
    AppStore, ManageCategory, StatusFilter, batch_add_tag_on_core, batch_delete_mods_on_core,
    batch_set_mods_enabled_on_core, clear_mod_preview_on_core, fix_skin_extensions_on_core,
    format_bytes, format_core_error, generate_skin_dds_preview_on_core, inspect_hangar_on_core,
    inspect_mission_on_core, inspect_sight_on_core, inspect_skin_on_core,
    load_sight_geometry_on_core, localized_vehicle_name, lock_and_run_for_manage,
    mark_sound_verified_on_core, patch_sight_match_exp_class_on_core, rename_mod_on_core,
    set_mod_favorite_on_core, set_mod_preview_bytes_on_core, set_mod_preview_from_path_on_core,
    set_mod_source_url_on_core, set_mod_tags_on_core, set_sound_bank_disabled_on_core,
    set_sound_domain_disabled_on_core, update_sight_targets_on_core,
};
use crate::theme::{role_color, warning_dot_color};

/// Header row height inside every WT Live-style `4:5` vertical poster card (`40px`).
const GRID_CARD_HEADER_HEIGHT_PX: f32 = 40.0;
/// Single-line vehicle / `.blk` info row height directly below the preview frame (`28px`).
const GRID_CARD_INFO_HEIGHT_PX: f32 = 28.0;
/// Bottom footer action bar height with subtle top divider (`44px`).
const GRID_CARD_FOOTER_HEIGHT_PX: f32 = 44.0;
/// Top + bottom `1px` border inset added by Material `Card::elevated` (`2px` total).
const GRID_CARD_BORDER_PX: f32 = 2.0;
/// Gap between adjacent poster cards in the Manage grid (`14px`).
const GRID_CARD_GAP_PX: f32 = 14.0;
/// Minimum measured grid container width in pixels to render 3-column poster card grids (falls
/// back to 2 columns below `780px`).
const GRID_THREE_COL_MIN_CONTAINER_WIDTH_PX: f32 = 780.0;
/// Minimum clamped card width used when deriving the dynamic `4:5` preview height (`200px`).
const GRID_CARD_MIN_WIDTH_PX: f32 = 200.0;
/// Total height of every compact 1-per-row sound list item and lifted drag placeholder (`64px`).
const SOUND_ROW_HEIGHT_PX: f32 = 64.0;
/// Inner height of every sound `Card::elevated` (`62px` inner + `2px` card border = `64px` total).
const SOUND_ROW_INNER_HEIGHT_PX: f32 = 62.0;
/// Vertical gap between consecutive sound rows (`8px`).
const SOUND_ROW_GAP_PX: f32 = 8.0;
/// Exact vertical pixel pitch between consecutive enabled sound rows (`64px + 8px = 72px`).
pub const SOUND_ROW_PITCH_PX: f32 = SOUND_ROW_HEIGHT_PX + SOUND_ROW_GAP_PX;
/// Smooth slide-transition duration for displaced non-dragged sound cards during live reordering.
const SOUND_SLIDE_DURATION: Duration = Duration::from_millis(200);
/// Fallback floating drag card width when row bounds have not yet been measured.
const SOUND_DRAG_PREVIEW_FALLBACK_WIDTH_PX: f32 = 640.0;
/// Maximum parsed [`SightGeometry`] entries retained in memory for 0ms repeat opens & `.blk` hops.
const MAX_SIGHT_GEOMETRY_CACHE_ENTRIES: usize = 32;
/// Debounce delay before displaying a loading indicator on slow `.blk` parses (`180ms`).
const SIGHT_LOADING_DEBOUNCE: Duration = Duration::from_millis(180);
/// Small forgiving vertical margin below the last enabled sound row before the disabled section
/// begins rejecting drags (`4px`, well above the divider and first disabled row).
const SOUND_ENABLED_DROP_MARGIN_PX: f32 = 4.0;

/// Action callback taking no payload.
pub type ManageActionFn = Rc<dyn Fn(&mut Window, &mut App)>;
/// Callback to scan local game surface(s) (`Some(kind)` for one category, `None` for all 6)
/// and open the two-stage `AdoptSheet` confirmation drawer.
pub type AdoptLocalFn = Rc<dyn Fn(Option<ModKind>, &mut Window, &mut App)>;
/// Callback to toggle a mod in the active playset (`kind`, `id`, `display_name`, `next_enabled`).
pub type ToggleModFn = Rc<dyn Fn(ModKind, String, String, bool, &mut Window, &mut App)>;
/// Callback to reorder an enabled sound mod to `target_index` (`id`, `display_name`, `target_index`).
pub type ReorderSoundFn = Rc<dyn Fn(String, String, usize, &mut Window, &mut App)>;
/// Callback to reveal a mod in OS Explorer (`kind`, `id`).
pub type RevealModFn = Rc<dyn Fn(ModKind, String, &mut Window, &mut App)>;
/// Callback to request confirmation for deleting a mod (`kind`, `id`, `display_name`).
pub type DeleteModFn = Rc<dyn Fn(ModKind, String, String, &mut Window, &mut App)>;
/// Callback to show a transient floating snackbar message.
pub type ManageToastFn = Rc<dyn Fn(SharedString, &mut Window, &mut App)>;

/// Pure helper updating the live drag-reorder preview order of enabled sound IDs.
///
/// Moves `dragged_id` within `preview_order` to `target_index` (clamped to `0..preview_order.len()`).
/// Returns `true` if the order actually changed, or `false` if `dragged_id` is not in
/// `preview_order` (for example, a disabled sound mod) or is already at `target_index`.
pub fn apply_live_sound_reorder(
    preview_order: &mut Vec<String>,
    dragged_id: &str,
    target_index: usize,
) -> bool {
    let Some(current_index) = preview_order.iter().position(|id| id == dragged_id) else {
        return false;
    };
    if preview_order.len() <= 1 {
        return false;
    }
    let clamped_target = target_index.min(preview_order.len() - 1);
    if current_index == clamped_target {
        return false;
    }
    let moved = preview_order.remove(current_index);
    preview_order.insert(clamped_target, moved);
    true
}

/// Computes vertical slide-animation start offsets (`start_dy` in logical pixels) for every
/// non-dragged enabled sound card whose slot index changed between `old_order` and `new_order`.
///
/// - Positive `start_dy` means the card moved **upward** (`old_idx > new_idx`) and glides from
///   `+start_dy` up to `0px`.
/// - Negative `start_dy` means the card moved **downward** (`old_idx < new_idx`) and glides from
///   `-|start_dy|` down to `0px`.
/// - The `dragged_id` card itself is never included.
pub fn compute_sound_slide_offsets(
    old_order: &[String],
    new_order: &[String],
    dragged_id: &str,
) -> HashMap<String, f32> {
    let old_positions: HashMap<&str, usize> = old_order
        .iter()
        .enumerate()
        .map(|(idx, id)| (id.as_str(), idx))
        .collect();
    let mut offsets = HashMap::new();
    for (new_idx, id) in new_order.iter().enumerate() {
        if id == dragged_id {
            continue;
        }
        if let Some(&old_idx) = old_positions.get(id.as_str())
            && old_idx != new_idx
        {
            let start_dy = (old_idx as f32 - new_idx as f32) * SOUND_ROW_PITCH_PX;
            offsets.insert(id.clone(), start_dy);
        }
    }
    offsets
}

/// Resolves which enabled sound slot index `cursor_y` targets from prepainted enabled row bounds.
///
/// Returns `None` when `has_disabled_section` is `true` and `cursor_y` enters the divider /
/// disabled-sounds zone below the last enabled row, ensuring enabled rows can never be dragged
/// into or below disabled rows.
pub fn resolve_sound_drag_slot(
    row_bounds: &[Bounds<Pixels>],
    cursor_y: Pixels,
    has_disabled_section: bool,
) -> Option<usize> {
    let last = row_bounds.last()?;
    if has_disabled_section && cursor_y > last.bottom() + px(SOUND_ENABLED_DROP_MARGIN_PX) {
        return None;
    }
    if cursor_y < row_bounds[0].top() {
        return Some(0);
    }
    for idx in 0..row_bounds.len().saturating_sub(1) {
        let midpoint = (row_bounds[idx].bottom() + row_bounds[idx + 1].top()) / 2.0;
        if cursor_y <= midpoint {
            return Some(idx);
        }
    }
    Some(row_bounds.len() - 1)
}

fn same_id_set(a: &[String], b: &[String]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let set_a: BTreeSet<&str> = a.iter().map(String::as_str).collect();
    let set_b: BTreeSet<&str> = b.iter().map(String::as_str).collect();
    set_a == set_b
}

/// Drag payload for live whole-card reordering of enabled sound mods via GPUI drag-and-drop.
#[derive(Clone)]
struct DraggedSound {
    mod_id: String,
    name: String,
    meta_line: String,
}

/// Elevated whole-card floating preview displayed directly beneath the cursor while dragging
/// an enabled sound row.
struct SoundDragPreview {
    name: String,
    meta_line: String,
    width: Pixels,
}

impl Render for SoundDragPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let meta_row = div()
            .flex()
            .items_center()
            .flex_nowrap()
            .gap(px(6.))
            .min_w_0()
            .overflow_hidden()
            .child(
                div().flex_shrink_0().child(
                    Text::label_medium(self.meta_line.clone())
                        .monospace(true)
                        .color(ColorRole::OnSurfaceVariant),
                ),
            );

        // Non-interactive visual replica of the right-side controls (reveal, delete, active Switch)
        // so the entire card floats cleanly without registering duplicate element IDs.
        let icon_color = role_color(ColorRole::OnSurfaceVariant, window, cx).opacity(0.85);
        let visual_controls = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .flex_shrink_0()
            .child(
                div()
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        symbol_icon(Symbol::FOLDER_OPEN)
                            .size(px(18.))
                            .color_override(icon_color),
                    ),
            )
            .child(
                div()
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        symbol_icon(Symbol::DELETE)
                            .size(px(18.))
                            .color_override(icon_color),
                    ),
            )
            .child(
                div()
                    .w(px(46.))
                    .h(px(26.))
                    .px(px(3.))
                    .rounded_full()
                    .bg(role_color(ColorRole::Primary, window, cx))
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(div().size(px(20.)).rounded_full().bg(role_color(
                        ColorRole::OnPrimary,
                        window,
                        cx,
                    ))),
            );

        div()
            .w(self.width)
            .h(px(SOUND_ROW_HEIGHT_PX))
            .px(px(16.))
            .rounded(px(12.))
            .bg(role_color(ColorRole::SurfaceContainerHighest, window, cx))
            .border_1()
            .border_color(role_color(ColorRole::Primary, window, cx).opacity(0.75))
            .shadow_lg()
            .flex()
            .items_center()
            .gap(px(12.))
            .overflow_hidden()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(px(3.))
                    .overflow_hidden()
                    .child(
                        Text::title_small(self.name.clone())
                            .color(ColorRole::OnSurface)
                            .truncate_to_container(),
                    )
                    .child(meta_row),
            )
            .child(visual_controls)
    }
}

/// Callbacks wired from [`crate::shell::AppShell`] into [`ManageView`].
#[derive(Clone)]
pub struct ManageCallbacks {
    /// Open native file picker for archives/files (`files: true, directories: false`).
    pub on_import_files: ManageActionFn,
    /// Open native folder picker (`files: false, directories: true`).
    pub on_import_folder: ManageActionFn,
    /// Scan local game surface(s) (`Some(kind)` or `None` for all 6) and open `AdoptSheet`.
    pub on_adopt_local: AdoptLocalFn,
    /// Toggle a mod in the active playset (`kind`, `id`, `display_name`, `next_enabled`).
    pub on_toggle_mod: ToggleModFn,
    /// Reorder an enabled sound mod to `target_index` (`id`, `display_name`, `target_index`).
    pub on_reorder_sound: ReorderSoundFn,
    /// Reveal mod directory/file in OS Explorer (`kind`, `id`).
    pub on_reveal_mod: RevealModFn,
    /// Request confirmation to delete a mod from library (`kind`, `id`, `display_name`).
    pub on_delete_mod: DeleteModFn,
    /// Show a floating snackbar notification.
    pub on_toast: LocToastFn,
}

/// Sort order for Manage resource grids (Skins, Sights, Hangars, Missions).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortOrder {
    /// Most recently imported first (default).
    #[default]
    ImportedDesc,
    /// Alphabetical display name ascending (ASCII case-insensitive).
    NameAsc,
    /// Largest on-disk footprint first.
    SizeDesc,
}

impl SortOrder {
    /// Cycles through available sort orders.
    pub const fn next(self) -> Self {
        match self {
            Self::ImportedDesc => Self::NameAsc,
            Self::NameAsc => Self::SizeDesc,
            Self::SizeDesc => Self::ImportedDesc,
        }
    }

    /// Returns the localized concise toolbar label for this sort order.
    pub fn label(self) -> String {
        match self {
            Self::ImportedDesc => rust_i18n::t!("detail_ux.sort_imported_desc").into_owned(),
            Self::NameAsc => rust_i18n::t!("detail_ux.sort_name_asc").into_owned(),
            Self::SizeDesc => rust_i18n::t!("detail_ux.sort_size_desc").into_owned(),
        }
    }
}

/// Image file extensions accepted by the cover image picker (`png/jpg/jpeg/webp/bmp/gif/tga`).
const PICKER_IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "gif", "tga"];

fn is_picker_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            PICKER_IMAGE_EXTENSIONS
                .iter()
                .any(|allowed| ext.eq_ignore_ascii_case(allowed))
        })
}

fn supports_multi_select(category: ManageCategory) -> bool {
    matches!(
        category,
        ManageCategory::Skins | ManageCategory::Sights | ManageCategory::Missions
    )
}

#[derive(Debug, Clone, Copy)]
struct CardInteractionState {
    is_read_only: bool,
    delete_disabled: bool,
}

/// Cache key for [`GridViewCache`], invalidated only when snapshot data, active playset,
/// category, filter, sort order, or search query actually change.
#[derive(Debug, Clone, PartialEq, Eq)]
struct GridViewCacheKey {
    revision: u64,
    manage_playset_id: Option<String>,
    category: ManageCategory,
    filter: StatusFilter,
    sort_order: SortOrder,
    favorites_only: bool,
    tag_filter: Option<String>,
    vehicle_filter: Option<String>,
    search_query: String,
}

/// Cached filtered & sorted indices for Manage resource grids so hover, scroll, drag, and
/// sidebar animation frames avoid full-catalog filtering, sorting, and tag-collection work.
#[derive(Debug, Clone)]
struct GridViewCache {
    key: GridViewCacheKey,
    filtered_indices: Vec<usize>,
    visible_ids: Vec<String>,
    available_tags: Vec<String>,
}

/// Mod management workspace backed by [`AppStore`].
pub struct ManageView {
    store: Entity<AppStore>,
    focus_handle: FocusHandle,
    category: ManageCategory,
    filter: StatusFilter,
    sort_order: SortOrder,
    favorites_only: bool,
    tag_filter: Option<String>,
    sound_locale_filter: Option<String>,
    vehicle_filter: Option<String>,
    playset_menu_open: bool,
    /// Scroll handle for the non-virtualized Sounds drag-and-drop priority list.
    scroll: ScrollHandle,
    /// Scroll handle for virtualized resource grids (Skins, Sights, Hangars, Missions).
    grid_scroll: UniformListScrollHandle,
    /// Cached filtered/sorted row indices, visible IDs, and available tags for the active grid.
    grid_cache: Option<GridViewCache>,
    /// Optimistic `(ModKind, mod_id) -> (optimistic_enabled, snapshot_revision)` overrides so
    /// Switch / Hangar radio toggles flip on the very next frame while reconcile runs off-thread.
    pending_toggles: HashMap<(ModKind, String), (bool, u64)>,
    /// Last rendered `manage_playset_id` so switching playsets clears stale optimistic toggles.
    last_manage_playset_id: Option<String>,
    /// Last prepainted width of the Manage grid container in logical pixels (`0.0` before frame 1),
    /// used to compute exact `4:5` (`preview_h = round(card_w * 5 / 4)`) poster heights at every
    /// window width and sidebar state.
    measured_grid_width: f32,
    playset_actions: PlaysetMenuActions,
    callbacks: ManageCallbacks,
    localization: Entity<LocalizationView>,

    // Multi-select batch action state (Skins, Sights, Missions)
    multi_select_mode: bool,
    selected_ids: BTreeSet<String>,
    batch_busy: bool,
    batch_tag_open: bool,
    batch_tag_input: Entity<TextFieldState>,
    batch_delete_dialog: Entity<DialogState>,

    // Transient in-memory state for live whole-card sound drag-reordering
    drag_sound_id: Option<String>,
    drag_sound_name: Option<String>,
    drag_original_order: Option<Vec<String>>,
    drag_preview_order: Option<Vec<String>>,
    drag_source_width: Option<Pixels>,
    /// Optimistic order retained for the brief window after drop until `apply_snapshot` lands
    /// with a new `revision`, avoiding any 1-frame snap-back flash.
    pending_reorder: Option<(u64, Option<String>, Vec<String>)>,
    /// Prepainted bounds of enabled sound rows in current vertical slot order.
    enabled_row_bounds: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    /// Active vertical slide animations `(start_dy_px, generation)` for non-dragged sound cards
    /// displaced during live drag reordering. Cleared when drag finishes so resting rows stay 0fps.
    sound_slide_anims: HashMap<String, (f32, u64)>,
    /// Monotonic counter bumped on each live slot shift so GPUI mounts a fresh slide animation.
    sound_slide_gen: u64,

    // Live search + shared inline fields for whichever modal detail sheet is open
    search_input: Entity<TextFieldState>,
    detail_rename_input: Entity<TextFieldState>,
    skin_deploy_folder_input: Entity<TextFieldState>,
    detail_tag_input: Entity<TextFieldState>,
    detail_url_input: Entity<TextFieldState>,
    detail_url_editing: bool,
    detail_preview_busy: bool,
    detail_meta_busy: bool,
    /// Ordered IDs of currently visible items in the active category for Prev/Next cycling.
    last_visible_ids: Vec<String>,

    // Global full-window Lightbox state above SideSheets
    lightbox_preview: Option<(PreviewSource, Option<[u32; 2]>)>,
    sight_reticle_lightbox_open: bool,
    lightbox_focus: FocusHandle,
    lightbox_scroll: ScrollHandle,
    /// Monotonic request generation ID discarding stale async Sight inspect/geometry responses.
    sight_geometry_req_gen: u64,
    /// Lightweight FIFO-capped in-memory cache of parsed `(sight_id, blk_rel_path) -> SightGeometry`
    /// so re-opening sights and stepping `.blk` files renders instantaneously at 0ms.
    sight_geometry_cache: HashMap<(String, String), SightGeometry>,
    sight_geometry_cache_order: VecDeque<(String, String)>,
    /// Deferred flag set by `set_category` (which has no `&mut Window`) so any open detail
    /// `SideSheet` and Lightbox are closed cleanly on the next render frame.
    close_sheets_pending: bool,

    // Scoped docked Sight Detail SideSheet state (strictly owned by ManageView)
    sight_detail_sheet: Entity<DialogState>,
    sight_detail_scroll: ScrollHandle,
    sight_detail_search_input: Entity<TextFieldState>,
    sight_detail_session: Option<SightDetailSession>,
    sight_blk_editor: Option<Entity<EditorState>>,

    // Scoped floating Skin Detail SideSheet state
    skin_detail_sheet: Entity<DialogState>,
    skin_detail_scroll: ScrollHandle,
    skin_detail_session: Option<SkinDetailSession>,
    skin_blk_editor: Option<Entity<EditorState>>,

    // Scoped floating Sound Detail & Effective `.bank` Map SideSheets
    sound_detail_sheet: Entity<DialogState>,
    sound_detail_scroll: ScrollHandle,
    sound_detail_session: Option<SoundDetailSession>,
    sound_effective_sheet: Entity<DialogState>,
    sound_effective_scroll: ScrollHandle,

    // Scoped floating Hangar / Mission Detail SideSheet state
    resource_detail_sheet: Entity<DialogState>,
    resource_detail_scroll: ScrollHandle,
    resource_detail_session: Option<ResourceDetailSession>,
    hangar_dof_near_input: Entity<TextFieldState>,
    hangar_dof_far_input: Entity<TextFieldState>,
    hangar_env_input: Entity<TextFieldState>,
    hangar_weather_input: Entity<TextFieldState>,
    resource_blk_editor: Option<Entity<EditorState>>,
    mission_vehicle_search_input: Entity<TextFieldState>,
    _subscriptions: Vec<Subscription>,
}

impl ManageView {
    /// Creates a new Manage view starting on `initial_category`.
    pub fn new(
        store: Entity<AppStore>,
        initial_category: ManageCategory,
        playset_actions: PlaysetMenuActions,
        callbacks: ManageCallbacks,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx.new(|cx| TextFieldState::new(window, cx));
        let detail_rename_input = cx.new(|cx| TextFieldState::new(window, cx));
        let skin_deploy_folder_input = cx.new(|cx| TextFieldState::new(window, cx));
        let detail_tag_input = cx.new(|cx| TextFieldState::new(window, cx));
        let detail_url_input = cx.new(|cx| TextFieldState::new(window, cx));
        let batch_tag_input = cx.new(|cx| TextFieldState::new(window, cx));
        let batch_delete_dialog = cx.new(DialogState::new);
        let sight_detail_sheet = cx.new(DialogState::new);
        let sight_detail_search_input = cx.new(|cx| TextFieldState::new(window, cx));
        let skin_detail_sheet = cx.new(DialogState::new);
        let sound_detail_sheet = cx.new(DialogState::new);
        let sound_effective_sheet = cx.new(DialogState::new);
        let resource_detail_sheet = cx.new(DialogState::new);
        let hangar_dof_near_input = cx.new(|cx| TextFieldState::new(window, cx));
        let hangar_dof_far_input = cx.new(|cx| TextFieldState::new(window, cx));
        let hangar_env_input = cx.new(|cx| TextFieldState::new(window, cx));
        let hangar_weather_input = cx.new(|cx| TextFieldState::new(window, cx));
        let mission_vehicle_search_input = cx.new(|cx| TextFieldState::new(window, cx));
        let subscriptions = vec![
            cx.subscribe_in(
                &search_input,
                window,
                |this, _, event: &TextFieldEvent, _, cx| {
                    if matches!(event, TextFieldEvent::Change) {
                        this.clear_sound_drag();
                        this.reset_grid_scroll();
                        cx.notify();
                    }
                },
            ),
            cx.subscribe_in(
                &detail_rename_input,
                window,
                |_this, _, event: &TextFieldEvent, _, cx| {
                    if matches!(event, TextFieldEvent::Change) {
                        cx.notify();
                    }
                },
            ),
            cx.subscribe_in(
                &skin_deploy_folder_input,
                window,
                |this, _, event: &TextFieldEvent, window, cx| match event {
                    TextFieldEvent::Change => cx.notify(),
                    TextFieldEvent::PressEnter { .. } => {
                        this.save_skin_deploy_folder(window, cx);
                    }
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &detail_tag_input,
                window,
                |this, _, event: &TextFieldEvent, window, cx| match event {
                    TextFieldEvent::Change => cx.notify(),
                    TextFieldEvent::PressEnter { .. } => {
                        this.add_active_detail_tag(window, cx);
                    }
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &detail_url_input,
                window,
                |this, _, event: &TextFieldEvent, window, cx| match event {
                    TextFieldEvent::Change => cx.notify(),
                    TextFieldEvent::PressEnter { .. } => {
                        this.save_active_detail_url(window, cx);
                    }
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &batch_tag_input,
                window,
                |this, _, event: &TextFieldEvent, window, cx| match event {
                    TextFieldEvent::Change => cx.notify(),
                    TextFieldEvent::PressEnter { .. } => {
                        this.run_batch_add_tag(window, cx);
                    }
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &sight_detail_search_input,
                window,
                |_this, _, event: &TextFieldEvent, _, cx| {
                    if matches!(event, TextFieldEvent::Change) {
                        cx.notify();
                    }
                },
            ),
            cx.subscribe_in(
                &hangar_dof_near_input,
                window,
                |_this, _, event: &TextFieldEvent, _, cx| {
                    if matches!(event, TextFieldEvent::Change) {
                        cx.notify();
                    }
                },
            ),
            cx.subscribe_in(
                &hangar_dof_far_input,
                window,
                |_this, _, event: &TextFieldEvent, _, cx| {
                    if matches!(event, TextFieldEvent::Change) {
                        cx.notify();
                    }
                },
            ),
            cx.subscribe_in(
                &hangar_env_input,
                window,
                |_this, _, event: &TextFieldEvent, _, cx| {
                    if matches!(event, TextFieldEvent::Change) {
                        cx.notify();
                    }
                },
            ),
            cx.subscribe_in(
                &hangar_weather_input,
                window,
                |_this, _, event: &TextFieldEvent, _, cx| {
                    if matches!(event, TextFieldEvent::Change) {
                        cx.notify();
                    }
                },
            ),
            cx.subscribe_in(
                &mission_vehicle_search_input,
                window,
                |_this, _, event: &TextFieldEvent, _, cx| {
                    if matches!(event, TextFieldEvent::Change) {
                        cx.notify();
                    }
                },
            ),
        ];

        let loc_callbacks = LocalizationCallbacks {
            on_import_files: Rc::clone(&callbacks.on_import_files),
            on_import_folder: Rc::clone(&callbacks.on_import_folder),
            on_adopt_loc: {
                let on_adopt = Rc::clone(&callbacks.on_adopt_local);
                Rc::new(move |window, cx| on_adopt(Some(ModKind::Localization), window, cx))
            },
            on_toast: Rc::clone(&callbacks.on_toast),
        };
        let localization = cx.new({
            let store = store.clone();
            move |cx| LocalizationView::new(store, loc_callbacks, window, cx)
        });
        let initial_manage_playset_id = store.read(cx).manage_playset_id().map(str::to_owned);
        Self {
            store,
            focus_handle: cx.focus_handle(),
            category: initial_category,
            filter: StatusFilter::All,
            sort_order: SortOrder::default(),
            favorites_only: false,
            tag_filter: None,
            sound_locale_filter: None,
            vehicle_filter: None,
            playset_menu_open: false,
            scroll: ScrollHandle::new(),
            grid_scroll: UniformListScrollHandle::new(),
            grid_cache: None,
            pending_toggles: HashMap::new(),
            last_manage_playset_id: initial_manage_playset_id,
            measured_grid_width: 0.0,
            playset_actions,
            callbacks,
            localization,
            multi_select_mode: false,
            selected_ids: BTreeSet::new(),
            batch_busy: false,
            batch_tag_open: false,
            batch_tag_input,
            batch_delete_dialog,
            drag_sound_id: None,
            drag_sound_name: None,
            drag_original_order: None,
            drag_preview_order: None,
            drag_source_width: None,
            pending_reorder: None,
            enabled_row_bounds: Rc::new(RefCell::new(Vec::new())),
            sound_slide_anims: HashMap::new(),
            sound_slide_gen: 0,
            search_input,
            detail_rename_input,
            skin_deploy_folder_input,
            detail_tag_input,
            detail_url_input,
            detail_url_editing: false,
            detail_preview_busy: false,
            detail_meta_busy: false,
            last_visible_ids: Vec::new(),
            lightbox_preview: None,
            sight_reticle_lightbox_open: false,
            lightbox_focus: cx.focus_handle(),
            lightbox_scroll: ScrollHandle::new(),
            sight_geometry_req_gen: 0,
            sight_geometry_cache: HashMap::new(),
            sight_geometry_cache_order: VecDeque::new(),
            close_sheets_pending: false,
            sight_detail_sheet,
            sight_detail_scroll: ScrollHandle::new(),
            sight_detail_search_input,
            sight_detail_session: None,
            sight_blk_editor: None,
            skin_detail_sheet,
            skin_detail_scroll: ScrollHandle::new(),
            skin_detail_session: None,
            skin_blk_editor: None,
            sound_detail_sheet,
            sound_detail_scroll: ScrollHandle::new(),
            sound_detail_session: None,
            sound_effective_sheet,
            sound_effective_scroll: ScrollHandle::new(),
            resource_detail_sheet,
            resource_detail_scroll: ScrollHandle::new(),
            resource_detail_session: None,
            hangar_dof_near_input,
            hangar_dof_far_input,
            hangar_env_input,
            hangar_weather_input,
            resource_blk_editor: None,
            mission_vehicle_search_input,
            _subscriptions: subscriptions,
        }
    }

    fn visible_ids(&self) -> &[String] {
        if self.category == ManageCategory::Sounds {
            &self.last_visible_ids
        } else {
            self.grid_cache
                .as_ref()
                .map_or(self.last_visible_ids.as_slice(), |c| {
                    c.visible_ids.as_slice()
                })
        }
    }

    fn reset_grid_scroll(&self) {
        let mut state = self.grid_scroll.0.borrow_mut();
        state.deferred_scroll_to_item = None;
        state.base_handle.set_offset(gpui::Point::default());
    }

    fn clamp_grid_scroll(&self, row_count: usize, row_height_px: f32) {
        let state = self.grid_scroll.0.borrow();
        let cur = state.base_handle.offset();
        if cur.y > px(0.) {
            state.base_handle.set_offset(gpui::point(cur.x, px(0.)));
            return;
        }
        if let Some(last_size) = state.last_item_size {
            let next_content_h = px(row_height_px) * row_count;
            let viewport_h = last_size.item.height;
            let max_scroll_y = (next_content_h - viewport_h).max(px(0.));
            if -cur.y > max_scroll_y {
                state
                    .base_handle
                    .set_offset(gpui::point(cur.x, -max_scroll_y));
            }
        }
    }

    fn effective_mod_enabled(
        &self,
        kind: ModKind,
        mod_id: &str,
        snap_enabled: bool,
        snap_revision: u64,
    ) -> bool {
        if let Some(&(optimistic, rev)) = self.pending_toggles.get(&(kind, mod_id.to_owned()))
            && rev == snap_revision
        {
            return optimistic;
        }
        snap_enabled
    }

    fn trigger_mod_toggle(
        &mut self,
        kind: ModKind,
        mod_id: String,
        display_name: String,
        next_enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rev = self.store.read(cx).manage_snapshot().revision;
        if kind == ModKind::Hangar && next_enabled {
            // Hangars are mutually exclusive: optimistically clear any currently active hangar
            // so the radio ring transfers cleanly on the very next frame.
            let prev_enabled_ids: Vec<String> = self
                .store
                .read(cx)
                .manage_snapshot()
                .hangars
                .items
                .iter()
                .filter(|i| i.enabled && i.record.id != mod_id)
                .map(|i| i.record.id.clone())
                .collect();
            for (k, v) in self.pending_toggles.iter_mut() {
                if k.0 == ModKind::Hangar && k.1 != mod_id && v.1 == rev {
                    v.0 = false;
                }
            }
            for prev_id in prev_enabled_ids {
                self.pending_toggles
                    .insert((ModKind::Hangar, prev_id), (false, rev));
            }
        }
        self.pending_toggles
            .insert((kind, mod_id.clone()), (next_enabled, rev));
        cx.notify();
        (self.callbacks.on_toggle_mod)(kind, mod_id, display_name, next_enabled, window, cx);
    }

    fn ensure_grid_cache(
        &mut self,
        snap: &AppSnapshot,
        manage_playset_id: Option<String>,
        search_query: String,
    ) -> &GridViewCache {
        let mut key = GridViewCacheKey {
            revision: snap.revision,
            manage_playset_id,
            category: self.category,
            filter: self.filter,
            sort_order: self.sort_order,
            favorites_only: self.favorites_only,
            tag_filter: self.tag_filter.clone(),
            vehicle_filter: self.vehicle_filter.clone(),
            search_query,
        };

        if self.grid_cache.as_ref().is_some_and(|c| c.key == key) {
            return self.grid_cache.as_ref().expect("grid cache checked above");
        }

        let available_tags: Vec<String> = match self.category {
            ManageCategory::Skins => {
                collect_unique_tags(snap.skins.items.iter().flat_map(|i| i.record.tags.iter()))
            }
            ManageCategory::Sights => {
                collect_unique_tags(snap.sights.items.iter().flat_map(|i| i.record.tags.iter()))
            }
            ManageCategory::Hangars => {
                collect_unique_tags(snap.hangars.items.iter().flat_map(|i| i.record.tags.iter()))
            }
            ManageCategory::Missions => collect_unique_tags(
                snap.missions
                    .items
                    .iter()
                    .flat_map(|i| i.record.tags.iter()),
            ),
            ManageCategory::Sounds | ManageCategory::Localization => Vec::new(),
        };

        if let Some(ref want) = self.tag_filter
            && !available_tags.iter().any(|t| t.eq_ignore_ascii_case(want))
        {
            self.tag_filter = None;
            key.tag_filter = None;
        }

        let filter = key.filter;
        let favorites_only = key.favorites_only;
        let sort_order = key.sort_order;
        let active_tag = key.tag_filter.as_deref();
        let active_vehicle = key.vehicle_filter.as_deref();
        let search_query_ref = key.search_query.as_str();
        let has_search = !search_query_ref.is_empty();
        let matches_str = |s: &str| s.to_lowercase().contains(search_query_ref);
        let matches_tag = |tags: &[String]| -> bool {
            match active_tag {
                Some(want) => tags.iter().any(|t| t.eq_ignore_ascii_case(want)),
                None => true,
            }
        };
        let matches_search_tags = |tags: &[String]| -> bool { tags.iter().any(|t| matches_str(t)) };

        let mut filtered_indices: Vec<usize> = match self.category {
            ManageCategory::Skins => {
                let mut indices: Vec<usize> = snap
                    .skins
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| {
                        filter.matches(item.enabled)
                            && (!favorites_only || item.record.favorite)
                            && matches_tag(&item.record.tags)
                            && active_vehicle.is_none_or(|veh| {
                                item.vehicle_display_names
                                    .iter()
                                    .any(|v| v.eq_ignore_ascii_case(veh))
                                    || item
                                        .record
                                        .vehicle_ids
                                        .iter()
                                        .any(|v| v.eq_ignore_ascii_case(veh))
                            })
                            && (!has_search
                                || matches_str(&item.record.display_name)
                                || matches_str(item.record.effective_deploy_folder())
                                || item.record.vehicle_ids.iter().any(|v| matches_str(v))
                                || item.vehicle_display_names.iter().any(|v| matches_str(v))
                                || item.record.blk_files.iter().any(|b| matches_str(b))
                                || matches_search_tags(&item.record.tags))
                    })
                    .map(|(idx, _)| idx)
                    .collect();
                sort_filtered_indices(&mut indices, &snap.skins.items, sort_order, |it| {
                    (
                        it.record.imported_at,
                        it.record.display_name.as_str(),
                        it.record.byte_size,
                    )
                });
                indices
            }
            ManageCategory::Sights => {
                if !self.sight_geometry_cache.is_empty() {
                    let valid_ids: BTreeSet<&str> = snap
                        .sights
                        .items
                        .iter()
                        .map(|i| i.record.id.as_str())
                        .collect();
                    self.prune_sight_geometry_cache(&valid_ids);
                }
                let mut indices: Vec<usize> = snap
                    .sights
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| {
                        filter.matches(item.enabled)
                            && (!favorites_only || item.record.favorite)
                            && matches_tag(&item.record.tags)
                            && (!has_search
                                || matches_str(&item.record.display_name)
                                || item.record.blk_files.iter().any(|b| matches_str(b))
                                || matches_search_tags(&item.record.tags)
                                || match &item.record.scope {
                                    SightScope::AllTanks => false,
                                    SightScope::Vehicles(vs) => vs.iter().any(|v| matches_str(v)),
                                })
                    })
                    .map(|(idx, _)| idx)
                    .collect();
                sort_filtered_indices(&mut indices, &snap.sights.items, sort_order, |it| {
                    (
                        it.record.imported_at,
                        it.record.display_name.as_str(),
                        it.record.byte_size,
                    )
                });
                indices
            }
            ManageCategory::Hangars => {
                let mut indices: Vec<usize> = snap
                    .hangars
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| {
                        filter.matches(item.enabled)
                            && (!favorites_only || item.record.favorite)
                            && matches_tag(&item.record.tags)
                            && (!has_search
                                || matches_str(&item.record.display_name)
                                || matches_str(&item.record.entry_blk)
                                || item.record.mission_blk.as_deref().is_some_and(matches_str)
                                || matches_search_tags(&item.record.tags))
                    })
                    .map(|(idx, _)| idx)
                    .collect();
                sort_filtered_indices(&mut indices, &snap.hangars.items, sort_order, |it| {
                    (
                        it.record.imported_at,
                        it.record.display_name.as_str(),
                        it.record.byte_size,
                    )
                });
                indices
            }
            ManageCategory::Missions => {
                let mut indices: Vec<usize> = snap
                    .missions
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| {
                        filter.matches(item.enabled)
                            && (!favorites_only || item.record.favorite)
                            && matches_tag(&item.record.tags)
                            && (!has_search
                                || matches_str(&item.record.display_name)
                                || item.record.mission_blks.iter().any(|b| matches_str(b))
                                || matches_search_tags(&item.record.tags))
                    })
                    .map(|(idx, _)| idx)
                    .collect();
                sort_filtered_indices(&mut indices, &snap.missions.items, sort_order, |it| {
                    (
                        it.record.imported_at,
                        it.record.display_name.as_str(),
                        it.record.byte_size,
                    )
                });
                indices
            }
            ManageCategory::Sounds | ManageCategory::Localization => Vec::new(),
        };

        let visible_ids: Vec<String> = match self.category {
            ManageCategory::Skins => filtered_indices
                .iter()
                .map(|&idx| snap.skins.items[idx].record.id.clone())
                .collect(),
            ManageCategory::Sights => filtered_indices
                .iter()
                .map(|&idx| snap.sights.items[idx].record.id.clone())
                .collect(),
            ManageCategory::Hangars => filtered_indices
                .iter()
                .map(|&idx| snap.hangars.items[idx].record.id.clone())
                .collect(),
            ManageCategory::Missions => filtered_indices
                .iter()
                .map(|&idx| snap.missions.items[idx].record.id.clone())
                .collect(),
            ManageCategory::Sounds | ManageCategory::Localization => {
                filtered_indices.clear();
                Vec::new()
            }
        };

        self.grid_cache = Some(GridViewCache {
            key,
            filtered_indices,
            visible_ids,
            available_tags,
        });
        self.grid_cache.as_ref().expect("grid cache just populated")
    }

    fn close_all_detail_sheets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sight_detail_session = None;
        self.skin_detail_session = None;
        self.sound_detail_session = None;
        self.resource_detail_session = None;
        self.sight_blk_editor = None;
        self.skin_blk_editor = None;
        self.resource_blk_editor = None;
        self.detail_url_editing = false;
        self.lightbox_preview = None;
        self.sight_reticle_lightbox_open = false;
        self.sight_geometry_req_gen = self.sight_geometry_req_gen.wrapping_add(1);
        self.detail_tag_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.detail_url_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.sight_detail_sheet.update(cx, |d, cx| {
            if d.is_open() {
                d.close(window, cx);
            }
        });
        self.skin_detail_sheet.update(cx, |d, cx| {
            if d.is_open() {
                d.close(window, cx);
            }
        });
        self.sound_detail_sheet.update(cx, |d, cx| {
            if d.is_open() {
                d.close(window, cx);
            }
        });
        self.sound_effective_sheet.update(cx, |d, cx| {
            if d.is_open() {
                d.close(window, cx);
            }
        });
        self.resource_detail_sheet.update(cx, |d, cx| {
            if d.is_open() {
                d.close(window, cx);
            }
        });
    }

    fn reset_detail_meta_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.detail_url_editing = false;
        self.detail_tag_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.detail_url_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
    }

    fn is_any_text_input_focused(&self, window: &Window, cx: &App) -> bool {
        [
            &self.search_input,
            &self.detail_rename_input,
            &self.sight_detail_search_input,
            &self.detail_tag_input,
            &self.detail_url_input,
            &self.batch_tag_input,
        ]
        .iter()
        .any(|input| input.read(cx).focus_handle(cx).is_focused(window))
    }

    fn active_detail_target(&self) -> Option<(ModKind, String)> {
        if let Some(s) = &self.skin_detail_session {
            Some((ModKind::Skin, s.skin_id.clone()))
        } else if let Some(s) = &self.sound_detail_session {
            Some((ModKind::Sound, s.sound_id.clone()))
        } else if let Some(s) = &self.sight_detail_session {
            Some((ModKind::Sight, s.sight_id.clone()))
        } else {
            self.resource_detail_session
                .as_ref()
                .map(|s| (s.mod_kind(), s.mod_id.clone()))
        }
    }

    fn active_detail_is_locked(&self, cx: &App) -> bool {
        let Some((kind, id)) = self.active_detail_target() else {
            return false;
        };
        let active_snap = self.store.read(cx).snapshot();
        if !active_snap.overview.game_running {
            return false;
        }
        match kind {
            ModKind::Skin => active_snap
                .skins
                .items
                .iter()
                .any(|i| i.enabled && i.record.id == id),
            ModKind::Sight => active_snap
                .sights
                .items
                .iter()
                .any(|i| i.enabled && i.record.id == id),
            ModKind::Sound => active_snap
                .sounds
                .items
                .iter()
                .any(|i| i.enabled && i.record.id == id),
            ModKind::Hangar => active_snap
                .hangars
                .items
                .iter()
                .any(|i| i.enabled && i.record.id == id),
            ModKind::Mission => active_snap
                .missions
                .items
                .iter()
                .any(|i| i.enabled && i.record.id == id),
            ModKind::Localization => false,
        }
    }

    fn step_active_detail(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((kind, current_id)) = self.active_detail_target() else {
            return;
        };
        let visible = self.visible_ids();
        let Some(pos) = visible.iter().position(|id| id == &current_id) else {
            return;
        };
        let target_idx = pos as isize + delta;
        if target_idx < 0 || target_idx as usize >= visible.len() {
            return;
        }
        let next_id = visible[target_idx as usize].clone();
        let snap = self.store.read(cx).manage_snapshot().clone();
        match kind {
            ModKind::Skin => {
                if let Some(item) = snap.skins.items.iter().find(|i| i.record.id == next_id) {
                    self.open_skin_detail(item.clone(), window, cx);
                }
            }
            ModKind::Sound => {
                if let Some(item) = snap.sounds.items.iter().find(|i| i.record.id == next_id) {
                    self.open_sound_detail(item, window, cx);
                }
            }
            ModKind::Sight => {
                if let Some(item) = snap.sights.items.iter().find(|i| i.record.id == next_id) {
                    self.open_sight_detail(item.record.clone(), window, cx);
                }
            }
            ModKind::Hangar => {
                if let Some(item) = snap.hangars.items.iter().find(|i| i.record.id == next_id) {
                    self.open_hangar_detail(item.record.clone(), window, cx);
                }
            }
            ModKind::Mission => {
                if let Some(item) = snap.missions.items.iter().find(|i| i.record.id == next_id) {
                    self.open_mission_detail(item.record.clone(), window, cx);
                }
            }
            ModKind::Localization => {}
        }
    }

    fn get_cached_sight_geometry(
        &self,
        sight_id: &str,
        blk_rel_path: Option<&str>,
    ) -> Option<SightGeometry> {
        let blk = blk_rel_path?;
        self.sight_geometry_cache
            .get(&(sight_id.to_owned(), blk.to_owned()))
            .cloned()
    }

    fn cache_sight_geometry(
        &mut self,
        sight_id: String,
        blk_rel_path: String,
        geom: SightGeometry,
    ) {
        let key = (sight_id, blk_rel_path);
        if self.sight_geometry_cache.contains_key(&key) {
            self.sight_geometry_cache_order.retain(|k| k != &key);
        } else if self.sight_geometry_cache.len() >= MAX_SIGHT_GEOMETRY_CACHE_ENTRIES
            && let Some(oldest) = self.sight_geometry_cache_order.pop_front()
        {
            self.sight_geometry_cache.remove(&oldest);
        }
        self.sight_geometry_cache.insert(key.clone(), geom);
        self.sight_geometry_cache_order.push_back(key);
    }

    fn prune_sight_geometry_cache(&mut self, valid_sight_ids: &BTreeSet<&str>) {
        if self.sight_geometry_cache.is_empty() {
            return;
        }
        self.sight_geometry_cache
            .retain(|(sid, _), _| valid_sight_ids.contains(sid.as_str()));
        self.sight_geometry_cache_order
            .retain(|(sid, _)| valid_sight_ids.contains(sid.as_str()));
    }

    fn arm_sight_loading_debounce(
        &self,
        sight_id: String,
        req_gen: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |weak, cx| {
            cx.background_executor().timer(SIGHT_LOADING_DEBOUNCE).await;
            let _ = weak.update(cx, |view, cx| {
                if view.sight_geometry_req_gen != req_gen {
                    return;
                }
                if let Some(sess) = view.sight_detail_session.as_mut()
                    && sess.sight_id == sight_id
                    && sess.geometry_loading
                    && sess.geometry.is_none()
                    && !sess.show_loading_indicator
                {
                    sess.show_loading_indicator = true;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn load_sight_geometry_async(
        &mut self,
        sight_id: String,
        blk_rel_path: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sight_geometry_req_gen = self.sight_geometry_req_gen.wrapping_add(1);
        let req_gen = self.sight_geometry_req_gen;
        let has_prev_geom = self
            .sight_detail_session
            .as_ref()
            .is_some_and(|s| s.geometry.is_some());
        if !has_prev_geom {
            self.arm_sight_loading_debounce(sight_id.clone(), req_gen, window, cx);
        }

        let core = self.store.read(cx).core_handle();
        let sight_id_for_match = sight_id.clone();
        cx.spawn_in(window, async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    load_sight_geometry_on_core(&core, &sight_id, blk_rel_path.as_deref())
                })
                .await;

            let _ = weak.update_in(cx, |view, _, cx| {
                if view.sight_geometry_req_gen != req_gen {
                    return;
                }
                let mut cached_entry = None;
                if let Some(sess) = view.sight_detail_session.as_mut()
                    && sess.sight_id == sight_id_for_match
                {
                    sess.geometry_loading = false;
                    sess.show_loading_indicator = false;
                    match res {
                        Ok((resolved_blk, geom)) => {
                            cached_entry =
                                Some((sight_id_for_match.clone(), resolved_blk, geom.clone()));
                            sess.geometry = Some(geom);
                            sess.geometry_error = None;
                        }
                        Err(_) => {
                            sess.geometry = None;
                            sess.geometry_error = Some(
                                rust_i18n::t!("detail_ux.sight_canvas_empty")
                                    .into_owned()
                                    .into(),
                            );
                        }
                    }
                    cx.notify();
                }
                if let Some((sid, blk, geom)) = cached_entry {
                    view.cache_sight_geometry(sid, blk, geom);
                }
            });
        })
        .detach();
    }

    fn update_sight_canvas_state(
        &mut self,
        next_state: SightCanvasState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut cache_hit = None;
        let mut reload = None;
        if let Some(sess) = self.sight_detail_session.as_ref()
            && sess.canvas_state.selected_blk_idx != next_state.selected_blk_idx
        {
            let blk_path = sess.blk_files.get(next_state.selected_blk_idx).cloned();
            if let Some(geom) = self.get_cached_sight_geometry(&sess.sight_id, blk_path.as_deref())
            {
                cache_hit = Some(geom);
            } else {
                reload = Some((sess.sight_id.clone(), blk_path));
            }
        }

        if let Some(sess) = self.sight_detail_session.as_mut() {
            let blk_changed = sess.canvas_state.selected_blk_idx != next_state.selected_blk_idx;
            sess.canvas_state = next_state;
            if blk_changed {
                if let Some(geom) = cache_hit {
                    self.sight_geometry_req_gen = self.sight_geometry_req_gen.wrapping_add(1);
                    sess.geometry = Some(geom);
                    sess.geometry_loading = false;
                    sess.show_loading_indicator = false;
                    sess.geometry_error = None;
                } else {
                    // Stale-while-revalidate: keep previous `sess.geometry` visible until the new
                    // `.blk` finishes parsing so rapid switching has zero loading/blank flash.
                    sess.geometry_loading = true;
                    sess.show_loading_indicator = false;
                    sess.geometry_error = None;
                }
            }
        }
        cx.notify();

        if let Some((sight_id, blk_path)) = reload {
            self.load_sight_geometry_async(sight_id, blk_path, window, cx);
        }
    }

    fn open_lightbox(
        &mut self,
        path: PathBuf,
        dimensions: Option<[u32; 2]>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sight_reticle_lightbox_open = false;
        self.lightbox_preview = Some((PreviewSource::Path(path), dimensions));
        self.lightbox_scroll.set_offset(gpui::Point::default());
        self.lightbox_focus.focus(window, cx);
        cx.notify();
    }

    fn open_sight_reticle_lightbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sight_detail_session.is_some() {
            self.lightbox_preview = None;
            self.sight_reticle_lightbox_open = true;
            self.lightbox_focus.focus(window, cx);
            cx.notify();
        }
    }

    fn close_lightbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let had_img = self.lightbox_preview.take().is_some();
        let had_reticle = std::mem::take(&mut self.sight_reticle_lightbox_open);
        if had_img || had_reticle {
            self.focus_handle.focus(window, cx);
            cx.notify();
        }
    }

    fn toggle_mod_favorite(
        &mut self,
        kind: ModKind,
        mod_id: String,
        next_favorite: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let core = self.store.read(cx).core_handle();
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        cx.spawn_in(window, async move |weak, cx| {
            let (res, snap) = cx
                .background_executor()
                .spawn(async move { set_mod_favorite_on_core(&core, kind, &mod_id, next_favorite) })
                .await;
            let _ = weak.update_in(cx, |_view, window, cx| {
                store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
                if let Err(err) = res {
                    on_toast(format_core_error(&err).into(), window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_active_detail_preview_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.detail_preview_busy || self.active_detail_is_locked(cx) {
            return;
        }
        let Some((kind, id)) = self.active_detail_target() else {
            return;
        };
        let prompt_msg = rust_i18n::t!("detail_ux.preview_pick_prompt").into_owned();
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(prompt_msg.into()),
        });
        cx.spawn_in(window, async move |weak, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(path) = paths.into_iter().find(|p| is_picker_image_path(p))
            {
                let _ = weak.update_in(cx, |view, window, cx| {
                    view.save_preview_from_path(kind, id, path, window, cx);
                });
            }
        })
        .detach();
    }

    fn paste_active_detail_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.detail_preview_busy || self.active_detail_is_locked(cx) {
            return;
        }
        let Some((kind, id)) = self.active_detail_target() else {
            return;
        };
        let Some(bytes) = read_clipboard_image_bytes(cx) else {
            (self.callbacks.on_toast)(
                rust_i18n::t!("detail_ux.preview_clipboard_empty_toast")
                    .into_owned()
                    .into(),
                window,
                cx,
            );
            return;
        };
        self.detail_preview_busy = true;
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let id_for_evict = id.clone();
        cx.spawn_in(window, async move |weak, cx| {
            let (res, snap) = cx
                .background_executor()
                .spawn(async move { set_mod_preview_bytes_on_core(&core, kind, &id, &bytes) })
                .await;
            let _ = weak.update_in(cx, |view, window, cx| {
                view.detail_preview_busy = false;
                let prev_snap = store.read(cx).snapshot().clone();
                evict_mod_preview_assets(&prev_snap, &snap, kind, &id_for_evict, cx);
                store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
                match res {
                    Ok(_) => {
                        if kind == ModKind::Sight
                            && let Some(sess) = view.sight_detail_session.as_mut()
                        {
                            sess.preview_mode = SightPreviewMode::Preview;
                        }
                        on_toast(
                            rust_i18n::t!("detail_ux.preview_updated_toast")
                                .into_owned()
                                .into(),
                            window,
                            cx,
                        );
                    }
                    Err(err) => on_toast(format_core_error(&err).into(), window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_preview_from_path(
        &mut self,
        kind: ModKind,
        id: String,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.detail_preview_busy || self.active_detail_is_locked(cx) {
            return;
        }
        self.detail_preview_busy = true;
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let id_for_evict = id.clone();
        cx.spawn_in(window, async move |weak, cx| {
            let (res, snap) = cx
                .background_executor()
                .spawn(async move { set_mod_preview_from_path_on_core(&core, kind, &id, &path) })
                .await;
            let _ = weak.update_in(cx, |view, window, cx| {
                view.detail_preview_busy = false;
                let prev_snap = store.read(cx).snapshot().clone();
                evict_mod_preview_assets(&prev_snap, &snap, kind, &id_for_evict, cx);
                store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
                match res {
                    Ok(_) => {
                        if kind == ModKind::Sight
                            && let Some(sess) = view.sight_detail_session.as_mut()
                        {
                            sess.preview_mode = SightPreviewMode::Preview;
                        }
                        on_toast(
                            rust_i18n::t!("detail_ux.preview_updated_toast")
                                .into_owned()
                                .into(),
                            window,
                            cx,
                        );
                    }
                    Err(err) => on_toast(format_core_error(&err).into(), window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn generate_active_skin_dds_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.detail_preview_busy || self.active_detail_is_locked(cx) {
            return;
        }
        let Some(skin_id) = self.skin_detail_session.as_ref().map(|s| s.skin_id.clone()) else {
            return;
        };
        self.detail_preview_busy = true;
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let id_for_evict = skin_id.clone();
        cx.spawn_in(window, async move |weak, cx| {
            let (res, snap) = cx
                .background_executor()
                .spawn(async move { generate_skin_dds_preview_on_core(&core, &skin_id) })
                .await;
            let _ = weak.update_in(cx, |view, window, cx| {
                view.detail_preview_busy = false;
                let prev_snap = store.read(cx).snapshot().clone();
                evict_mod_preview_assets(&prev_snap, &snap, ModKind::Skin, &id_for_evict, cx);
                store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
                match res {
                    Ok(_) => on_toast(
                        rust_i18n::t!("detail_ux.preview_updated_toast")
                            .into_owned()
                            .into(),
                        window,
                        cx,
                    ),
                    Err(err) => on_toast(format_core_error(&err).into(), window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn clear_active_detail_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.detail_preview_busy || self.active_detail_is_locked(cx) {
            return;
        }
        let Some((kind, id)) = self.active_detail_target() else {
            return;
        };
        self.detail_preview_busy = true;
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let id_for_evict = id.clone();
        cx.spawn_in(window, async move |weak, cx| {
            let (res, snap) = cx
                .background_executor()
                .spawn(async move { clear_mod_preview_on_core(&core, kind, &id) })
                .await;
            let _ = weak.update_in(cx, |view, window, cx| {
                view.detail_preview_busy = false;
                let prev_snap = store.read(cx).snapshot().clone();
                evict_mod_preview_assets(&prev_snap, &snap, kind, &id_for_evict, cx);
                store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
                match res {
                    Ok(()) => on_toast(
                        rust_i18n::t!("detail_ux.preview_cleared_toast")
                            .into_owned()
                            .into(),
                        window,
                        cx,
                    ),
                    Err(err) => on_toast(format_core_error(&err).into(), window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_active_detail_favorite(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.detail_meta_busy {
            return;
        }
        let Some((kind, id)) = self.active_detail_target() else {
            return;
        };
        let current = {
            let snap = self.store.read(cx).manage_snapshot();
            find_mod_meta(snap, kind, &id)
                .map(|m| m.favorite)
                .unwrap_or(false)
        };
        self.detail_meta_busy = true;
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        cx.spawn_in(window, async move |weak, cx| {
            let (res, snap) = cx
                .background_executor()
                .spawn(async move { set_mod_favorite_on_core(&core, kind, &id, !current) })
                .await;
            let _ = weak.update_in(cx, |view, window, cx| {
                view.detail_meta_busy = false;
                store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
                if let Err(err) = res {
                    on_toast(format_core_error(&err).into(), window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_active_detail_enabled(
        &mut self,
        next_enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((kind, id)) = self.active_detail_target() else {
            return;
        };
        let display_name = {
            let snap = self.store.read(cx).manage_snapshot();
            find_mod_meta(snap, kind, &id)
                .map(|m| m.display_name)
                .unwrap_or_default()
        };
        self.trigger_mod_toggle(kind, id, display_name, next_enabled, window, cx);
    }

    fn add_active_detail_tag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.detail_meta_busy || self.active_detail_is_locked(cx) {
            return;
        }
        let raw_tag = self.detail_tag_input.read(cx).value().trim().to_owned();
        if raw_tag.is_empty() {
            return;
        }
        let Some((kind, id)) = self.active_detail_target() else {
            return;
        };
        let mut next_tags = {
            let snap = self.store.read(cx).manage_snapshot();
            find_mod_meta(snap, kind, &id)
                .map(|m| m.tags)
                .unwrap_or_default()
        };
        if !next_tags.iter().any(|t| t.eq_ignore_ascii_case(&raw_tag)) {
            next_tags.push(raw_tag);
        }
        self.detail_tag_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.detail_meta_busy = true;
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        cx.spawn_in(window, async move |weak, cx| {
            let (res, snap) = cx
                .background_executor()
                .spawn(async move { set_mod_tags_on_core(&core, kind, &id, next_tags) })
                .await;
            let _ = weak.update_in(cx, |view, window, cx| {
                view.detail_meta_busy = false;
                store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
                if let Err(err) = res {
                    on_toast(format_core_error(&err).into(), window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_active_detail_tag(
        &mut self,
        tag: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.detail_meta_busy || self.active_detail_is_locked(cx) {
            return;
        }
        let Some((kind, id)) = self.active_detail_target() else {
            return;
        };
        let next_tags: Vec<String> = {
            let snap = self.store.read(cx).manage_snapshot();
            find_mod_meta(snap, kind, &id)
                .map(|m| {
                    m.tags
                        .into_iter()
                        .filter(|t| !t.eq_ignore_ascii_case(&tag))
                        .collect()
                })
                .unwrap_or_default()
        };
        self.detail_meta_busy = true;
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        cx.spawn_in(window, async move |weak, cx| {
            let (res, snap) = cx
                .background_executor()
                .spawn(async move { set_mod_tags_on_core(&core, kind, &id, next_tags) })
                .await;
            let _ = weak.update_in(cx, |view, window, cx| {
                view.detail_meta_busy = false;
                store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
                if let Err(err) = res {
                    on_toast(format_core_error(&err).into(), window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_edit_active_detail_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_detail_is_locked(cx) {
            return;
        }
        let current_url = self
            .active_detail_target()
            .and_then(|(kind, id)| {
                let snap = self.store.read(cx).manage_snapshot();
                find_mod_meta(snap, kind, &id).and_then(|m| m.source_url)
            })
            .unwrap_or_default();
        self.detail_url_input.update(cx, |input, cx| {
            input.set_value(current_url, window, cx);
        });
        self.detail_url_editing = true;
        cx.notify();
    }

    fn save_active_detail_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.detail_meta_busy || self.active_detail_is_locked(cx) {
            return;
        }
        let Some((kind, id)) = self.active_detail_target() else {
            return;
        };
        let trimmed = self.detail_url_input.read(cx).value().trim().to_owned();
        let next_url = (!trimmed.is_empty()).then_some(trimmed);
        let cleared = next_url.is_none();
        self.detail_meta_busy = true;
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        cx.spawn_in(window, async move |weak, cx| {
            let (res, snap) = cx
                .background_executor()
                .spawn(async move { set_mod_source_url_on_core(&core, kind, &id, next_url) })
                .await;
            let _ = weak.update_in(cx, |view, window, cx| {
                view.detail_meta_busy = false;
                store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
                match res {
                    Ok(()) => {
                        view.detail_url_editing = false;
                        let key = if cleared {
                            "detail_ux.source_url_cleared_toast"
                        } else {
                            "detail_ux.source_url_saved_toast"
                        };
                        on_toast(rust_i18n::t!(key).into_owned().into(), window, cx);
                    }
                    Err(err) => on_toast(format_core_error(&err).into(), window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn clear_active_detail_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.detail_meta_busy || self.active_detail_is_locked(cx) {
            return;
        }
        let Some((kind, id)) = self.active_detail_target() else {
            return;
        };
        self.detail_meta_busy = true;
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        cx.spawn_in(window, async move |weak, cx| {
            let (res, snap) = cx
                .background_executor()
                .spawn(async move { set_mod_source_url_on_core(&core, kind, &id, None) })
                .await;
            let _ = weak.update_in(cx, |view, window, cx| {
                view.detail_meta_busy = false;
                view.detail_url_editing = false;
                store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
                match res {
                    Ok(()) => on_toast(
                        rust_i18n::t!("detail_ux.source_url_cleared_toast")
                            .into_owned()
                            .into(),
                        window,
                        cx,
                    ),
                    Err(err) => on_toast(format_core_error(&err).into(), window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_sound_detail_domain(
        &mut self,
        domain: SoundDomainTag,
        disabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (core, target_playset_id) = {
            let s = self.store.read(cx);
            (s.core_handle(), s.manage_playset_id().map(str::to_owned))
        };
        let Some(playset_id) = target_playset_id else {
            return;
        };
        let Some(sound_id) = self
            .sound_detail_session
            .as_ref()
            .map(|s| s.sound_id.clone())
        else {
            return;
        };
        let matching_keys: Vec<String> = self
            .store
            .read(cx)
            .manage_snapshot()
            .sounds
            .items
            .iter()
            .find(|i| i.record.id == sound_id)
            .map(|i| {
                i.record
                    .bank_files
                    .iter()
                    .filter(|b| classify_bank_domain(b) == domain)
                    .map(|b| b.to_ascii_lowercase())
                    .collect()
            })
            .unwrap_or_default();

        let op_gen = if let Some(sess) = self.sound_detail_session.as_mut() {
            sess.bank_op_gen = sess.bank_op_gen.wrapping_add(1);
            let op_gen = sess.bank_op_gen;
            for key in &matching_keys {
                sess.pending_bank_disabled
                    .insert(key.clone(), (disabled, op_gen));
            }
            op_gen
        } else {
            return;
        };
        cx.notify();

        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let domain_label = localized_sound_domain_name(&domain);
        let sound_id_for_match = sound_id.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let (res, snap) = cx
                .background_executor()
                .spawn(async move {
                    set_sound_domain_disabled_on_core(
                        &core,
                        Some(&playset_id),
                        &sound_id,
                        domain,
                        disabled,
                    )
                })
                .await;

            let _ = weak.update_in(cx, |view, window, cx| {
                store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
                if let Some(s) = view.sound_detail_session.as_mut()
                    && s.sound_id == sound_id_for_match
                {
                    for key in &matching_keys {
                        if s.pending_bank_disabled
                            .get(key)
                            .is_some_and(|&(_, g)| g == op_gen)
                        {
                            s.pending_bank_disabled.remove(key);
                        }
                    }
                }
                match res {
                    Ok(()) => {
                        let msg = if disabled {
                            rust_i18n::t!(
                                "detail_ux.sound_domain_toggled_off",
                                domain = domain_label
                            )
                            .into_owned()
                        } else {
                            rust_i18n::t!(
                                "detail_ux.sound_domain_toggled_on",
                                domain = domain_label
                            )
                            .into_owned()
                        };
                        on_toast(msg.into(), window, cx);
                    }
                    Err(err) => on_toast(format_core_error(&err).into(), window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_card_selection(
        &mut self,
        mod_id: String,
        enter_multi_select: bool,
        cx: &mut Context<Self>,
    ) {
        if !supports_multi_select(self.category) {
            return;
        }
        if enter_multi_select {
            self.multi_select_mode = true;
        }
        if !self.selected_ids.remove(&mod_id) {
            self.selected_ids.insert(mod_id);
        }
        cx.notify();
    }

    fn run_batch_set_enabled(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.batch_busy || self.selected_ids.is_empty() || !supports_multi_select(self.category)
        {
            return;
        }
        let (core, playset_id) = {
            let s = self.store.read(cx);
            (s.core_handle(), s.manage_playset_id().map(str::to_owned))
        };
        if playset_id.is_none() {
            return;
        }
        let kind = self.category.to_mod_kind();
        let ids: Vec<String> = self.selected_ids.iter().cloned().collect();
        self.batch_busy = true;
        cx.notify();

        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        cx.spawn_in(window, async move |weak, cx| {
            let (res, snap) = cx
                .background_executor()
                .spawn(async move {
                    batch_set_mods_enabled_on_core(
                        &core,
                        playset_id.as_deref(),
                        kind,
                        &ids,
                        enabled,
                    )
                })
                .await;
            let _ = weak.update_in(cx, |view, window, cx| {
                view.batch_busy = false;
                store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
                match res {
                    Ok(changed) => {
                        let msg = if enabled {
                            rust_i18n::t!("detail_ux.batch_enabled_toast", count = changed)
                                .into_owned()
                        } else {
                            rust_i18n::t!("detail_ux.batch_disabled_toast", count = changed)
                                .into_owned()
                        };
                        on_toast(msg.into(), window, cx);
                    }
                    Err(err) => on_toast(format_core_error(&err).into(), window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_batch_add_tag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.batch_busy || self.selected_ids.is_empty() || !supports_multi_select(self.category)
        {
            return;
        }
        let tag = self.batch_tag_input.read(cx).value().trim().to_owned();
        if tag.is_empty() {
            return;
        }
        let kind = self.category.to_mod_kind();
        let ids: Vec<String> = self.selected_ids.iter().cloned().collect();
        self.batch_busy = true;
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let tag_for_bg = tag.clone();
        cx.spawn_in(window, async move |weak, cx| {
            let (res, snap) = cx
                .background_executor()
                .spawn(async move { batch_add_tag_on_core(&core, kind, &ids, &tag_for_bg) })
                .await;
            let _ = weak.update_in(cx, |view, window, cx| {
                view.batch_busy = false;
                store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
                match res {
                    Ok(updated) => {
                        view.batch_tag_open = false;
                        view.batch_tag_input
                            .update(cx, |i, cx| i.set_value("", window, cx));
                        on_toast(
                            rust_i18n::t!(
                                "detail_ux.batch_tagged_toast",
                                count = updated,
                                tag = tag
                            )
                            .into_owned()
                            .into(),
                            window,
                            cx,
                        );
                    }
                    Err(err) => on_toast(format_core_error(&err).into(), window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm_batch_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.batch_busy || self.selected_ids.is_empty() || !supports_multi_select(self.category)
        {
            return;
        }
        let kind = self.category.to_mod_kind();
        let ids: Vec<String> = self.selected_ids.iter().cloned().collect();
        self.batch_busy = true;
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        cx.spawn_in(window, async move |weak, cx| {
            let (res, snap) = cx
                .background_executor()
                .spawn(async move { batch_delete_mods_on_core(&core, kind, &ids) })
                .await;
            let _ = weak.update_in(cx, |view, window, cx| {
                view.batch_busy = false;
                store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
                match res {
                    Ok(deleted) => {
                        view.selected_ids.clear();
                        view.multi_select_mode = false;
                        view.batch_tag_open = false;
                        on_toast(
                            rust_i18n::t!("detail_ux.batch_deleted_toast", count = deleted)
                                .into_owned()
                                .into(),
                            window,
                            cx,
                        );
                    }
                    Err(err) => on_toast(format_core_error(&err).into(), window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn make_detail_meta_callbacks(&self, cx: &mut Context<Self>) -> DetailMetaCallbacks {
        let weak = cx.entity().downgrade();
        let active_target = self.active_detail_target();
        let active_preview = active_target.as_ref().and_then(|(kind, id)| {
            let snap = self.store.read(cx).manage_snapshot();
            find_mod_meta(snap, *kind, id)
                .and_then(|m| m.preview_path.map(|p| (p, m.preview_dimensions)))
        });

        DetailMetaCallbacks {
            on_prev: {
                let weak = weak.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| view.step_active_detail(-1, window, cx));
                })
            },
            on_next: {
                let weak = weak.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| view.step_active_detail(1, window, cx));
                })
            },
            on_toggle_favorite: {
                let weak = weak.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.toggle_active_detail_favorite(window, cx);
                    });
                })
            },
            on_toggle_enabled: {
                let weak = weak.clone();
                Rc::new(move |checked, window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.toggle_active_detail_enabled(checked, window, cx);
                    });
                })
            },
            on_add_tag: {
                let weak = weak.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| view.add_active_detail_tag(window, cx));
                })
            },
            on_remove_tag: {
                let weak = weak.clone();
                Rc::new(move |tag, window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.remove_active_detail_tag(tag, window, cx);
                    });
                })
            },
            on_start_edit_url: {
                let weak = weak.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.start_edit_active_detail_url(window, cx);
                    });
                })
            },
            on_cancel_edit_url: {
                let weak = weak.clone();
                Rc::new(move |_, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.detail_url_editing = false;
                        cx.notify();
                    });
                })
            },
            on_save_url: {
                let weak = weak.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| view.save_active_detail_url(window, cx));
                })
            },
            on_clear_url: {
                let weak = weak.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| view.clear_active_detail_url(window, cx));
                })
            },
            on_open_url: Rc::new(move |url, _, cx| {
                cx.open_url(&url);
            }),
            preview: PreviewPaneCallbacks {
                on_pick_file: Some({
                    let weak = weak.clone();
                    Rc::new(move |window, cx| {
                        let _ = weak.update(cx, |view, cx| {
                            view.pick_active_detail_preview_file(window, cx);
                        });
                    })
                }),
                on_paste_clipboard: Some({
                    let weak = weak.clone();
                    Rc::new(move |window, cx| {
                        let _ = weak.update(cx, |view, cx| {
                            view.paste_active_detail_preview(window, cx);
                        });
                    })
                }),
                on_drop_file: Some({
                    let weak = weak.clone();
                    let target = active_target.clone();
                    Rc::new(move |path, window, cx| {
                        if let Some((kind, id)) = target.clone() {
                            let _ = weak.update(cx, |view, cx| {
                                view.save_preview_from_path(kind, id, path, window, cx);
                            });
                        }
                    })
                }),
                on_generate_dds: Some({
                    let weak = weak.clone();
                    Rc::new(move |window, cx| {
                        let _ = weak.update(cx, |view, cx| {
                            view.generate_active_skin_dds_preview(window, cx);
                        });
                    })
                }),
                on_clear: Some({
                    let weak = weak.clone();
                    Rc::new(move |window, cx| {
                        let _ = weak.update(cx, |view, cx| {
                            view.clear_active_detail_preview(window, cx);
                        });
                    })
                }),
                on_open_lightbox: active_preview.map(|(path, dims)| {
                    let weak = weak.clone();
                    Rc::new(move |window: &mut Window, cx: &mut App| {
                        let _ = weak.update(cx, |view, cx| {
                            view.open_lightbox(path.clone(), dims, window, cx);
                        });
                    }) as crate::components::preview_pane::PreviewActionFn
                }),
            },
        }
    }

    fn build_detail_meta_state(
        &self,
        snap: &AppSnapshot,
        kind: ModKind,
        mod_id: &str,
        is_read_only: bool,
        is_locked: bool,
    ) -> Option<DetailMetaState> {
        let info = find_mod_meta(snap, kind, mod_id)?;
        let visible = self.visible_ids();
        let position = visible
            .iter()
            .position(|id| id == mod_id)
            .map(|idx| (idx, visible.len()));
        Some(DetailMetaState {
            position,
            enabled: self.effective_mod_enabled(kind, mod_id, info.enabled, snap.revision),
            is_hangar: kind == ModKind::Hangar,
            favorite: info.favorite,
            tags: info.tags,
            source_url: info.source_url,
            source_url_editing: self.detail_url_editing,
            preview_path: info.preview_path,
            preview_dimensions: info.preview_dimensions,
            preview_busy: self.detail_preview_busy,
            meta_busy: self.detail_meta_busy,
            is_read_only,
            is_locked,
        })
    }

    fn open_sight_detail(
        &mut self,
        record: SightRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Open immediately using in-memory SightRecord metadata so clicking a Sight card has
        // zero synchronous I/O latency; run inspect + .blk geometry parsing off the UI thread.
        self.close_all_detail_sheets(window, cx);
        self.reset_detail_meta_inputs(window, cx);
        let mut session = SightDetailSession::from_record_optimistic(&record);
        let init_name = session.display_name.clone();
        let fallback_blk = session.blk_files.first().cloned();
        let sight_id = session.sight_id.clone();
        let cached_initial = self.get_cached_sight_geometry(&sight_id, fallback_blk.as_deref());
        let has_cached = cached_initial.is_some();
        if let Some(geom) = cached_initial {
            session.geometry = Some(geom);
            session.geometry_loading = false;
            session.show_loading_indicator = false;
        }
        self.detail_rename_input.update(cx, |input, cx| {
            input.set_value(init_name, window, cx);
        });
        self.sight_detail_search_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.sight_detail_session = Some(session);
        self.sight_detail_sheet
            .update(cx, |d, cx| d.open(window, cx));

        self.sight_geometry_req_gen = self.sight_geometry_req_gen.wrapping_add(1);
        let req_gen = self.sight_geometry_req_gen;
        if !has_cached {
            self.arm_sight_loading_debounce(sight_id.clone(), req_gen, window, cx);
        }
        let core = self.store.read(cx).core_handle();
        let sight_id_for_match = sight_id.clone();
        cx.notify();

        cx.spawn_in(window, async move |weak, cx| {
            let (details_res, geom_res) = cx
                .background_executor()
                .spawn(async move {
                    let details_res = inspect_sight_on_core(&core, &sight_id);
                    if has_cached {
                        return (details_res, None);
                    }
                    let first_blk = details_res
                        .as_ref()
                        .ok()
                        .and_then(|d| d.blk_files.first().cloned())
                        .or(fallback_blk);
                    let geom_res =
                        load_sight_geometry_on_core(&core, &sight_id, first_blk.as_deref());
                    (details_res, Some(geom_res))
                })
                .await;

            let _ = weak.update_in(cx, |view, _, cx| {
                if view.sight_geometry_req_gen != req_gen {
                    return;
                }
                let mut cached_entry = None;
                if let Some(sess) = view.sight_detail_session.as_mut()
                    && sess.sight_id == sight_id_for_match
                {
                    if let Ok(details) = details_res {
                        sess.apply_inspected_details(details);
                    }
                    if let Some(geom_res) = geom_res {
                        sess.geometry_loading = false;
                        sess.show_loading_indicator = false;
                        match geom_res {
                            Ok((resolved_blk, geom)) => {
                                cached_entry =
                                    Some((sight_id_for_match.clone(), resolved_blk, geom.clone()));
                                sess.geometry = Some(geom);
                                sess.geometry_error = None;
                            }
                            Err(_) => {
                                sess.geometry = None;
                                sess.geometry_error = Some(
                                    rust_i18n::t!("detail_ux.sight_canvas_empty")
                                        .into_owned()
                                        .into(),
                                );
                            }
                        }
                    }
                    cx.notify();
                }
                if let Some((sid, blk, geom)) = cached_entry {
                    view.cache_sight_geometry(sid, blk, geom);
                }
            });
        })
        .detach();
    }

    fn apply_sight_targets_change(
        &mut self,
        next_targets: Option<Vec<String>>,
        clear_search: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sess) = self.sight_detail_session.as_mut() else {
            return;
        };
        if sess.saving {
            return;
        }
        let sight_id = sess.sight_id.clone();
        let auto_patch_all_tanks = !sess.details.has_subdir_layout
            && next_targets
                .as_ref()
                .is_some_and(|list| list.iter().any(|t| t.eq_ignore_ascii_case("all_tanks")));
        sess.saving = true;
        if clear_search {
            self.sight_detail_search_input.update(cx, |input, cx| {
                input.set_value("", window, cx);
            });
        }
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let targets_for_bg = next_targets.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let (res, snap) = cx
                .background_executor()
                .spawn(async move {
                    update_sight_targets_on_core(
                        &core,
                        &sight_id,
                        targets_for_bg,
                        auto_patch_all_tanks,
                    )
                })
                .await;

            let _ = weak.update_in(cx, |view, window, cx| {
                store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
                match res {
                    Ok(_) => {
                        if let Some(s) = view.sight_detail_session.as_mut() {
                            s.saving = false;
                            s.applied_targets = next_targets;
                            if auto_patch_all_tanks {
                                s.details.missing_match_exp_class_count = 0;
                            }
                        }
                    }
                    Err(err) => {
                        if let Some(s) = view.sight_detail_session.as_mut() {
                            s.saving = false;
                        }
                        on_toast(format_core_error(&err).into(), window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn add_sight_target(&mut self, target_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sess) = self.sight_detail_session.as_ref() else {
            return;
        };
        if sess.saving {
            return;
        }
        let next = match &sess.applied_targets {
            None => vec![target_id],
            Some(existing) => {
                let mut list = existing.clone();
                if !list.iter().any(|t| t.eq_ignore_ascii_case(&target_id)) {
                    list.push(target_id);
                }
                list
            }
        };
        self.apply_sight_targets_change(Some(next), true, window, cx);
    }

    fn remove_sight_target(
        &mut self,
        target_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sess) = self.sight_detail_session.as_ref() else {
            return;
        };
        if sess.saving {
            return;
        }
        let Some(existing) = &sess.applied_targets else {
            return;
        };
        let next: Vec<String> = existing
            .iter()
            .filter(|t| !t.eq_ignore_ascii_case(&target_id))
            .cloned()
            .collect();
        self.apply_sight_targets_change(Some(next), false, window, cx);
    }

    fn patch_sight_detail_match(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sess) = self.sight_detail_session.as_mut() else {
            return;
        };
        if sess.saving || sess.details.has_subdir_layout {
            return;
        }
        let sight_id = sess.sight_id.clone();
        sess.saving = true;
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);

        cx.spawn_in(window, async move |weak, cx| {
            let (res, snap) = cx
                .background_executor()
                .spawn(async move { patch_sight_match_exp_class_on_core(&core, &sight_id) })
                .await;

            let _ = weak.update_in(cx, |view, window, cx| {
                store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
                match res {
                    Ok((patch_report, _)) => {
                        if let Some(s) = view.sight_detail_session.as_mut() {
                            s.saving = false;
                            s.byte_size = patch_report.total_bytes;
                            s.details.missing_match_exp_class_count = 0;
                        }
                        let msg = if patch_report.patched_files > 0 {
                            rust_i18n::t!(
                                "manage.sight_detail.patched_toast",
                                count = patch_report.patched_files
                            )
                            .into_owned()
                        } else {
                            rust_i18n::t!("manage.sight_detail.already_valid_toast").into_owned()
                        };
                        on_toast(msg.into(), window, cx);
                    }
                    Err(err) => {
                        if let Some(s) = view.sight_detail_session.as_mut() {
                            s.saving = false;
                        }
                        on_toast(format_core_error(&err).into(), window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_sight_detail_params(
        &mut self,
        blk_rel: String,
        patch: wingman_core::SightParamPatch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sess) = self.sight_detail_session.as_mut() else {
            return;
        };
        if sess.saving || sess.blk_editor_saving {
            return;
        }
        let sight_id = sess.sight_id.clone();
        sess.saving = true;
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let manage_playset_id = self.store.read(cx).manage_playset_id().map(str::to_owned);
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let sight_id_bg = sight_id.clone();
        let blk_rel_bg = blk_rel.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    patch_sight_params_on_core(
                        &core,
                        manage_playset_id,
                        &sight_id_bg,
                        &blk_rel_bg,
                        &patch,
                    )
                })
                .await;

            let _ = weak.update_in(cx, |view, window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                match res {
                    Ok(()) => {
                        view.sight_geometry_cache
                            .remove(&(sight_id.clone(), blk_rel.clone()));
                        if let Some(s) = view.sight_detail_session.as_mut() {
                            s.saving = false;
                            s.param_draft = None;
                        }
                        view.load_sight_geometry_async(sight_id, Some(blk_rel), window, cx);
                        on_toast(
                            rust_i18n::t!("manage.resource_detail.blk_saved_toast")
                                .into_owned()
                                .into(),
                            window,
                            cx,
                        );
                    }
                    Err(err) => {
                        if let Some(s) = view.sight_detail_session.as_mut() {
                            s.saving = false;
                        }
                        on_toast(format_core_error(&err).into(), window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_sight_blk_editor(
        &mut self,
        blk_rel: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sess) = self.sight_detail_session.as_mut() else {
            return;
        };
        if sess.blk_editor_loading {
            return;
        }
        let sight_id = sess.sight_id.clone();
        sess.blk_editor_open = true;
        sess.blk_editor_loading = true;
        sess.blk_editor_error = None;
        sess.blk_editor_rel = Some(blk_rel.clone());
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let blk_rel_bg = blk_rel.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { read_sight_blk_text_on_core(&core, &sight_id, &blk_rel_bg) })
                .await;

            let _ = weak.update_in(cx, |view, window, cx| {
                match res {
                    Ok(text) => {
                        let editor = create_sight_blk_editor_state(text.clone(), false, window, cx);
                        view.sight_blk_editor = Some(editor);
                        if let Some(s) = view.sight_detail_session.as_mut() {
                            s.blk_editor_loading = false;
                            s.blk_editor_original = text;
                            s.blk_editor_rel = Some(blk_rel);
                            s.blk_editor_error = None;
                        }
                    }
                    Err(err) => {
                        if let Some(s) = view.sight_detail_session.as_mut() {
                            s.blk_editor_loading = false;
                            s.blk_editor_error = Some(format_core_error(&err).into());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_sight_blk_editor(
        &mut self,
        blk_rel: String,
        content: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sess) = self.sight_detail_session.as_mut() else {
            return;
        };
        if sess.blk_editor_saving || sess.saving {
            return;
        }
        let sight_id = sess.sight_id.clone();
        sess.blk_editor_saving = true;
        sess.blk_editor_error = None;
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let manage_playset_id = self.store.read(cx).manage_playset_id().map(str::to_owned);
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let sight_id_bg = sight_id.clone();
        let blk_rel_bg = blk_rel.clone();
        let content_bg = content.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    save_sight_blk_text_on_core(
                        &core,
                        manage_playset_id,
                        &sight_id_bg,
                        &blk_rel_bg,
                        &content_bg,
                    )
                })
                .await;

            let _ = weak.update_in(cx, |view, window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                match res {
                    Ok(()) => {
                        view.sight_geometry_cache
                            .remove(&(sight_id.clone(), blk_rel.clone()));
                        if let Some(s) = view.sight_detail_session.as_mut() {
                            s.blk_editor_saving = false;
                            s.blk_editor_original = content;
                            s.blk_editor_error = None;
                            s.param_draft = None;
                        }
                        view.load_sight_geometry_async(sight_id, Some(blk_rel), window, cx);
                        on_toast(
                            rust_i18n::t!("manage.resource_detail.blk_saved_toast")
                                .into_owned()
                                .into(),
                            window,
                            cx,
                        );
                    }
                    Err(err) => {
                        let msg = format_core_error(&err);
                        if let Some(s) = view.sight_detail_session.as_mut() {
                            s.blk_editor_saving = false;
                            s.blk_editor_error = Some(msg.clone().into());
                        }
                        on_toast(msg.into(), window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn rename_sight_detail(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let new_name = self.detail_rename_input.read(cx).value().trim().to_owned();
        if new_name.is_empty() {
            return;
        }
        let Some(sess) = self.sight_detail_session.as_mut() else {
            return;
        };
        if sess.renaming || sess.saving || new_name == sess.display_name {
            return;
        }
        let sight_id = sess.sight_id.clone();
        sess.renaming = true;
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let name_for_bg = new_name.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let (res, snap) =
                cx.background_executor()
                    .spawn(async move {
                        rename_mod_on_core(&core, ModKind::Sight, &sight_id, &name_for_bg)
                    })
                    .await;

            let _ = weak.update_in(cx, |view, window, cx| {
                store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
                match res {
                    Ok(_) => {
                        if let Some(s) = view.sight_detail_session.as_mut() {
                            s.renaming = false;
                            s.display_name = new_name.clone();
                        }
                        on_toast(
                            rust_i18n::t!("manage.renamed_toast", name = new_name)
                                .into_owned()
                                .into(),
                            window,
                            cx,
                        );
                    }
                    Err(err) => {
                        if let Some(s) = view.sight_detail_session.as_mut() {
                            s.renaming = false;
                        }
                        on_toast(format_core_error(&err).into(), window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_skin_detail(
        &mut self,
        item: SkinViewItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let core = self.store.read(cx).core_handle();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let skin_id = item.record.id.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { inspect_skin_on_core(&core, &skin_id) })
                .await;

            let _ = weak.update_in(cx, |view, window, cx| match res {
                Ok(details) => {
                    view.close_all_detail_sheets(window, cx);
                    let session = SkinDetailSession::from_item(&item, details);
                    let init_name = session.display_name.clone();
                    let init_folder = session.details.deploy_folder_name.clone();
                    view.detail_rename_input.update(cx, |input, cx| {
                        input.set_value(init_name, window, cx);
                    });
                    view.skin_deploy_folder_input.update(cx, |input, cx| {
                        input.set_value(init_folder, window, cx);
                    });
                    view.skin_detail_session = Some(session);
                    view.skin_detail_sheet
                        .update(cx, |d, cx| d.open(window, cx));
                    cx.notify();
                }
                Err(err) => {
                    on_toast(format_core_error(&err).into(), window, cx);
                }
            });
        })
        .detach();
    }

    fn rename_skin_detail(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let new_name = self.detail_rename_input.read(cx).value().trim().to_owned();
        if new_name.is_empty() {
            return;
        }
        let Some(sess) = self.skin_detail_session.as_mut() else {
            return;
        };
        if sess.renaming || sess.saving || new_name == sess.display_name {
            return;
        }
        let skin_id = sess.skin_id.clone();
        sess.renaming = true;
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let name_for_bg = new_name.clone();
        let id_for_inspect = skin_id.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let (res, snap, refreshed_details) = cx
                .background_executor()
                .spawn(async move {
                    let (r, snap) =
                        rename_mod_on_core(&core, ModKind::Skin, &skin_id, &name_for_bg);
                    let details = if r.is_ok() {
                        inspect_skin_on_core(&core, &id_for_inspect).ok()
                    } else {
                        None
                    };
                    (r, snap, details)
                })
                .await;

            let _ = weak.update_in(cx, |view, window, cx| {
                store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
                match res {
                    Ok(_) => {
                        if let Some(s) = view.skin_detail_session.as_mut() {
                            s.renaming = false;
                            s.display_name = new_name.clone();
                            if let Some(det) = refreshed_details {
                                s.details = det;
                            }
                        }
                        on_toast(
                            rust_i18n::t!("manage.renamed_toast", name = new_name)
                                .into_owned()
                                .into(),
                            window,
                            cx,
                        );
                    }
                    Err(err) => {
                        if let Some(s) = view.skin_detail_session.as_mut() {
                            s.renaming = false;
                        }
                        on_toast(format_core_error(&err).into(), window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_edit_skin_deploy_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sess) = self.skin_detail_session.as_mut() else {
            return;
        };
        if sess.deploy_folder_saving || sess.saving {
            return;
        }
        let current = sess.details.deploy_folder_name.clone();
        sess.deploy_folder_editing = true;
        self.skin_deploy_folder_input.update(cx, |input, cx| {
            input.set_value(current, window, cx);
        });
        cx.notify();
    }

    fn cancel_edit_skin_deploy_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sess) = self.skin_detail_session.as_mut() else {
            return;
        };
        if sess.deploy_folder_saving {
            return;
        }
        let current = sess.details.deploy_folder_name.clone();
        sess.deploy_folder_editing = false;
        self.skin_deploy_folder_input.update(cx, |input, cx| {
            input.set_value(current, window, cx);
        });
        cx.notify();
    }

    fn save_skin_deploy_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let new_folder = self
            .skin_deploy_folder_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        if new_folder.is_empty() {
            return;
        }
        let Some(sess) = self.skin_detail_session.as_mut() else {
            return;
        };
        if sess.deploy_folder_saving || sess.saving || new_folder == sess.details.deploy_folder_name
        {
            return;
        }
        let skin_id = sess.skin_id.clone();
        sess.deploy_folder_saving = true;
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let manage_pid = self.store.read(cx).manage_playset_id().map(str::to_owned);
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let folder_for_bg = new_folder.clone();
        let id_for_inspect = skin_id.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let (res, active_snap, manage_snap, refreshed_details) = cx
                .background_executor()
                .spawn(async move {
                    let (r, active_snap, manage_snap) =
                        set_skin_deploy_folder_on_core(&core, manage_pid, &skin_id, &folder_for_bg);
                    let details = if r.is_ok() {
                        inspect_skin_on_core(&core, &id_for_inspect).ok()
                    } else {
                        None
                    };
                    (r, active_snap, manage_snap, details)
                })
                .await;

            let _ = weak.update_in(cx, |view, window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                match res {
                    Ok((effective_folder, _)) => {
                        if let Some(s) = view.skin_detail_session.as_mut() {
                            s.deploy_folder_saving = false;
                            s.deploy_folder_editing = false;
                            if let Some(det) = refreshed_details {
                                s.details = det;
                            } else {
                                s.details.deploy_folder_name = effective_folder.clone();
                            }
                        }
                        view.skin_deploy_folder_input.update(cx, |input, cx| {
                            input.set_value(effective_folder.clone(), window, cx);
                        });
                        on_toast(
                            rust_i18n::t!(
                                "manage.skin_detail.deploy_folder_saved_toast",
                                folder = effective_folder
                            )
                            .into_owned()
                            .into(),
                            window,
                            cx,
                        );
                    }
                    Err(err) => {
                        if let Some(s) = view.skin_detail_session.as_mut() {
                            s.deploy_folder_saving = false;
                        }
                        on_toast(format_core_error(&err).into(), window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn fix_skin_detail_extensions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sess) = self.skin_detail_session.as_mut() else {
            return;
        };
        if sess.saving {
            return;
        }
        let skin_id = sess.skin_id.clone();
        sess.saving = true;
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let id_for_inspect = skin_id.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let (res, snap, refreshed_details) = cx
                .background_executor()
                .spawn(async move {
                    let (r, snap) = fix_skin_extensions_on_core(&core, &skin_id);
                    let details = if r.is_ok() {
                        inspect_skin_on_core(&core, &id_for_inspect).ok()
                    } else {
                        None
                    };
                    (r, snap, details)
                })
                .await;

            let _ = weak.update_in(cx, |view, window, cx| {
                store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
                match res {
                    Ok((fix_report, _)) => {
                        if let Some(s) = view.skin_detail_session.as_mut() {
                            s.saving = false;
                            s.byte_size = fix_report.total_bytes;
                            if let Some(det) = refreshed_details {
                                s.details = det;
                            }
                        }
                        on_toast(
                            rust_i18n::t!(
                                "manage.skin_detail.fixed_toast",
                                count = fix_report.fixed_entries
                            )
                            .into_owned()
                            .into(),
                            window,
                            cx,
                        );
                    }
                    Err(err) => {
                        if let Some(s) = view.skin_detail_session.as_mut() {
                            s.saving = false;
                        }
                        on_toast(format_core_error(&err).into(), window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn clean_skin_detail_orphans(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sess) = self.skin_detail_session.as_mut() else {
            return;
        };
        if sess.saving {
            return;
        }
        let skin_id = sess.skin_id.clone();
        sess.saving = true;
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let manage_playset_id = self.store.read(cx).manage_playset_id().map(str::to_owned);
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let id_for_inspect = skin_id.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let (res, active_snap, manage_snap, refreshed_details) = cx
                .background_executor()
                .spawn(async move {
                    let (r, active_snap, manage_snap) =
                        clean_skin_orphan_textures_on_core(&core, manage_playset_id, &skin_id);
                    let details = if r.is_ok() {
                        inspect_skin_on_core(&core, &id_for_inspect).ok()
                    } else {
                        None
                    };
                    (r, active_snap, manage_snap, details)
                })
                .await;

            let _ = weak.update_in(cx, |view, window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                match res {
                    Ok(report) => {
                        if let Some(s) = view.skin_detail_session.as_mut() {
                            s.saving = false;
                            s.byte_size = report.total_bytes;
                            if let Some(det) = refreshed_details {
                                s.details = det;
                            }
                        }
                        on_toast(
                            rust_i18n::t!(
                                "manage.skin_detail.orphan_banner",
                                count = report.removed_count,
                                size = format_bytes(report.freed_bytes)
                            )
                            .into_owned()
                            .into(),
                            window,
                            cx,
                        );
                    }
                    Err(err) => {
                        if let Some(s) = view.skin_detail_session.as_mut() {
                            s.saving = false;
                        }
                        on_toast(format_core_error(&err).into(), window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_skin_blk_editor(
        &mut self,
        blk_rel: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sess) = self.skin_detail_session.as_mut() else {
            return;
        };
        if sess.blk_editor_loading {
            return;
        }
        let skin_id = sess.skin_id.clone();
        sess.blk_editor_open = true;
        sess.blk_editor_loading = true;
        sess.blk_editor_error = None;
        sess.blk_editor_rel = Some(blk_rel.clone());
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let blk_rel_bg = blk_rel.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { read_skin_blk_text_on_core(&core, &skin_id, &blk_rel_bg) })
                .await;

            let _ = weak.update_in(cx, |view, window, cx| {
                match res {
                    Ok(text) => {
                        let editor = create_skin_blk_editor_state(text.clone(), false, window, cx);
                        view.skin_blk_editor = Some(editor);
                        if let Some(s) = view.skin_detail_session.as_mut() {
                            s.blk_editor_loading = false;
                            s.blk_editor_original = text;
                            s.blk_editor_rel = Some(blk_rel);
                            s.blk_editor_error = None;
                        }
                    }
                    Err(err) => {
                        if let Some(s) = view.skin_detail_session.as_mut() {
                            s.blk_editor_loading = false;
                            s.blk_editor_error = Some(format_core_error(&err).into());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_skin_blk_editor(
        &mut self,
        blk_rel: String,
        content: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sess) = self.skin_detail_session.as_mut() else {
            return;
        };
        if sess.blk_editor_saving || sess.saving {
            return;
        }
        let skin_id = sess.skin_id.clone();
        sess.blk_editor_saving = true;
        sess.blk_editor_error = None;
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let manage_playset_id = self.store.read(cx).manage_playset_id().map(str::to_owned);
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let id_for_inspect = skin_id.clone();
        let content_bg = content.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let (res, active_snap, manage_snap, refreshed_details) = cx
                .background_executor()
                .spawn(async move {
                    let (r, active_snap, manage_snap) = save_skin_blk_text_on_core(
                        &core,
                        manage_playset_id,
                        &skin_id,
                        &blk_rel,
                        &content_bg,
                    );
                    let details = if r.is_ok() {
                        inspect_skin_on_core(&core, &id_for_inspect).ok()
                    } else {
                        None
                    };
                    (r, active_snap, manage_snap, details)
                })
                .await;

            let _ = weak.update_in(cx, |view, window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                match res {
                    Ok(()) => {
                        if let Some(s) = view.skin_detail_session.as_mut() {
                            s.blk_editor_saving = false;
                            s.blk_editor_original = content;
                            s.blk_editor_error = None;
                            if let Some(det) = refreshed_details {
                                s.details = det;
                            }
                        }
                        on_toast(
                            rust_i18n::t!("manage.resource_detail.blk_saved_toast")
                                .into_owned()
                                .into(),
                            window,
                            cx,
                        );
                    }
                    Err(err) => {
                        let msg = format_core_error(&err);
                        if let Some(s) = view.skin_detail_session.as_mut() {
                            s.blk_editor_saving = false;
                            s.blk_editor_error = Some(msg.clone().into());
                        }
                        on_toast(msg.into(), window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_sound_detail(
        &mut self,
        item: &SoundViewItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_all_detail_sheets(window, cx);
        let init_name = item.record.display_name.clone();
        self.detail_rename_input.update(cx, |input, cx| {
            input.set_value(init_name, window, cx);
        });
        self.sound_detail_session = Some(SoundDetailSession {
            sound_id: item.record.id.clone(),
            renaming: false,
            saving: false,
            pending_bank_disabled: HashMap::new(),
            bank_op_gen: 0,
        });
        self.sound_detail_sheet
            .update(cx, |d, cx| d.open(window, cx));
        cx.notify();
    }

    fn rename_sound_detail(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let new_name = self.detail_rename_input.read(cx).value().trim().to_owned();
        if new_name.is_empty() {
            return;
        }
        let Some(sess) = self.sound_detail_session.as_mut() else {
            return;
        };
        if sess.renaming || sess.saving {
            return;
        }
        let sound_id = sess.sound_id.clone();
        sess.renaming = true;
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let name_for_bg = new_name.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let (res, snap) =
                cx.background_executor()
                    .spawn(async move {
                        rename_mod_on_core(&core, ModKind::Sound, &sound_id, &name_for_bg)
                    })
                    .await;

            let _ = weak.update_in(cx, |view, window, cx| {
                store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
                if let Some(s) = view.sound_detail_session.as_mut() {
                    s.renaming = false;
                }
                match res {
                    Ok(_) => on_toast(
                        rust_i18n::t!("manage.renamed_toast", name = new_name)
                            .into_owned()
                            .into(),
                        window,
                        cx,
                    ),
                    Err(err) => on_toast(format_core_error(&err).into(), window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_sound_detail_bank(
        &mut self,
        bank_name: String,
        disabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (core, target_playset_id) = {
            let s = self.store.read(cx);
            (s.core_handle(), s.manage_playset_id().map(str::to_owned))
        };
        let Some(playset_id) = target_playset_id else {
            return;
        };
        let bank_key = bank_name.to_ascii_lowercase();
        let (sound_id, op_gen) = if let Some(sess) = self.sound_detail_session.as_mut() {
            sess.bank_op_gen = sess.bank_op_gen.wrapping_add(1);
            let op_gen = sess.bank_op_gen;
            sess.pending_bank_disabled
                .insert(bank_key.clone(), (disabled, op_gen));
            (sess.sound_id.clone(), op_gen)
        } else {
            return;
        };
        cx.notify();

        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let bank_for_bg = bank_name.clone();
        let sound_id_for_match = sound_id.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let (res, snap) = cx
                .background_executor()
                .spawn(async move {
                    set_sound_bank_disabled_on_core(
                        &core,
                        &playset_id,
                        &sound_id,
                        &bank_for_bg,
                        disabled,
                    )
                })
                .await;

            let _ = weak.update_in(cx, |view, window, cx| {
                store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
                if let Some(s) = view.sound_detail_session.as_mut()
                    && s.sound_id == sound_id_for_match
                    && s.pending_bank_disabled
                        .get(&bank_key)
                        .is_some_and(|&(_, g)| g == op_gen)
                {
                    s.pending_bank_disabled.remove(&bank_key);
                }
                match res {
                    Ok(_) => {
                        let msg = if disabled {
                            rust_i18n::t!("manage.sound_detail.bank_toggled_off", bank = bank_name)
                                .into_owned()
                        } else {
                            rust_i18n::t!("manage.sound_detail.bank_toggled_on", bank = bank_name)
                                .into_owned()
                        };
                        on_toast(msg.into(), window, cx);
                    }
                    Err(err) => on_toast(format_core_error(&err).into(), window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn mark_sound_detail_verified(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sess) = self.sound_detail_session.as_mut() else {
            return;
        };
        if sess.saving {
            return;
        }
        let sound_id = sess.sound_id.clone();
        let display_name = self
            .store
            .read(cx)
            .manage_snapshot()
            .sounds
            .items
            .iter()
            .find(|i| i.record.id == sound_id)
            .map(|i| i.record.display_name.clone())
            .unwrap_or_default();
        sess.saving = true;
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);

        cx.spawn_in(window, async move |weak, cx| {
            let (res, snap) = cx
                .background_executor()
                .spawn(async move { mark_sound_verified_on_core(&core, &sound_id) })
                .await;

            let _ = weak.update_in(cx, |view, window, cx| {
                store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
                if let Some(s) = view.sound_detail_session.as_mut() {
                    s.saving = false;
                }
                match res {
                    Ok(()) => on_toast(
                        rust_i18n::t!("manage.sound_detail.verified_toast", name = display_name)
                            .into_owned()
                            .into(),
                        window,
                        cx,
                    ),
                    Err(err) => on_toast(format_core_error(&err).into(), window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_hangar_detail(
        &mut self,
        record: HangarRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (core, playset_id) = {
            let s = self.store.read(cx);
            (s.core_handle(), s.manage_playset_id().map(str::to_owned))
        };
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let hangar_id = record.id.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let details = inspect_hangar_on_core(&core, &hangar_id, playset_id.as_deref())?;
                    let initial_tweaks = {
                        let guard = core.lock().expect("WingmanCore mutex poisoned");
                        guard
                            .read_mod_blk_text(ModKind::Hangar, &hangar_id, &details.entry_blk)
                            .ok()
                            .map(|text| extract_hangar_tweak_values(&text))
                            .unwrap_or_default()
                    };
                    Ok::<_, Box<wingman_core::CoreError>>((details, initial_tweaks))
                })
                .await;

            let _ = weak.update_in(cx, |view, window, cx| match res {
                Ok((details, tweaks)) => {
                    view.close_all_detail_sheets(window, cx);
                    let init_name = record.display_name.clone();
                    view.detail_rename_input.update(cx, |input, cx| {
                        input.set_value(init_name, window, cx);
                    });
                    view.apply_hangar_tweak_inputs(&tweaks, window, cx);
                    view.resource_blk_editor = None;
                    view.resource_detail_session = Some(ResourceDetailSession {
                        mod_id: record.id,
                        display_name: record.display_name,
                        byte_size: record.byte_size,
                        kind: ResourceDetailKind::Hangar(details),
                        saving: false,
                        blk_editor_open: false,
                        blk_editor_loading: false,
                        blk_editor_saving: false,
                        blk_editor_baseline: String::new(),
                        blk_editor_error: None,
                        vehicle_picker_open: false,
                    });
                    view.resource_detail_sheet
                        .update(cx, |d, cx| d.open(window, cx));
                    cx.notify();
                }
                Err(err) => on_toast(format_core_error(&err).into(), window, cx),
            });
        })
        .detach();
    }

    fn apply_hangar_tweak_inputs(
        &mut self,
        tweaks: &(String, String, String, String),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hangar_dof_near_input.update(cx, |input, cx| {
            input.set_value(tweaks.0.clone(), window, cx);
        });
        self.hangar_dof_far_input.update(cx, |input, cx| {
            input.set_value(tweaks.1.clone(), window, cx);
        });
        self.hangar_env_input.update(cx, |input, cx| {
            input.set_value(tweaks.2.clone(), window, cx);
        });
        self.hangar_weather_input.update(cx, |input, cx| {
            input.set_value(tweaks.3.clone(), window, cx);
        });
    }

    fn open_mission_detail(
        &mut self,
        record: MissionRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (core, playset_id) = {
            let s = self.store.read(cx);
            (s.core_handle(), s.manage_playset_id().map(str::to_owned))
        };
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let mission_id = record.id.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let res =
                cx.background_executor()
                    .spawn(async move {
                        inspect_mission_on_core(&core, &mission_id, playset_id.as_deref())
                    })
                    .await;

            let _ = weak.update_in(cx, |view, window, cx| match res {
                Ok(details) => {
                    view.close_all_detail_sheets(window, cx);
                    let init_name = record.display_name.clone();
                    view.detail_rename_input.update(cx, |input, cx| {
                        input.set_value(init_name, window, cx);
                    });
                    view.mission_vehicle_search_input.update(cx, |input, cx| {
                        input.set_value("", window, cx);
                    });
                    view.resource_blk_editor = None;
                    view.resource_detail_session = Some(ResourceDetailSession {
                        mod_id: record.id,
                        display_name: record.display_name,
                        byte_size: record.byte_size,
                        kind: ResourceDetailKind::Mission(details),
                        saving: false,
                        blk_editor_open: false,
                        blk_editor_loading: false,
                        blk_editor_saving: false,
                        blk_editor_baseline: String::new(),
                        blk_editor_error: None,
                        vehicle_picker_open: false,
                    });
                    view.resource_detail_sheet
                        .update(cx, |d, cx| d.open(window, cx));
                    cx.notify();
                }
                Err(err) => on_toast(format_core_error(&err).into(), window, cx),
            });
        })
        .detach();
    }

    fn patch_hangar_params_detail(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let near_raw = self
            .hangar_dof_near_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let far_raw = self.hangar_dof_far_input.read(cx).value().trim().to_owned();
        let env_raw = self.hangar_env_input.read(cx).value().trim().to_owned();
        let weather_raw = self.hangar_weather_input.read(cx).value().trim().to_owned();

        let dof_near_amount = if near_raw.is_empty() {
            None
        } else if let Ok(v) = near_raw.parse::<f32>() {
            Some(v)
        } else {
            return;
        };
        let dof_far_amount = if far_raw.is_empty() {
            None
        } else if let Ok(v) = far_raw.parse::<f32>() {
            Some(v)
        } else {
            return;
        };
        let patch = HangarParamPatch {
            dof_near_amount,
            dof_far_amount,
            env: (!env_raw.is_empty()).then_some(env_raw),
            weather: (!weather_raw.is_empty()).then_some(weather_raw),
        };
        if patch.dof_near_amount.is_none()
            && patch.dof_far_amount.is_none()
            && patch.env.is_none()
            && patch.weather.is_none()
        {
            return;
        }

        let Some(sess) = self.resource_detail_session.as_mut() else {
            return;
        };
        let ResourceDetailKind::Hangar(ref h) = sess.kind else {
            return;
        };
        if sess.saving {
            return;
        }
        let mod_id = sess.mod_id.clone();
        let entry_blk = h.entry_blk.clone();
        let refresh_editor = sess.blk_editor_open;
        sess.saving = true;
        cx.notify();

        let (core, manage_playset_id) = {
            let s = self.store.read(cx);
            (s.core_handle(), s.manage_playset_id().map(str::to_owned))
        };
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);

        cx.spawn_in(window, async move |weak, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    lock_and_run_for_manage(&core, manage_playset_id.clone(), |c| {
                        c.patch_hangar_params(&mod_id, &patch).map_err(Box::new)?;
                        let details = c
                            .inspect_hangar(&mod_id, manage_playset_id.as_deref())
                            .map_err(Box::new)?;
                        let refreshed_text = if refresh_editor {
                            c.read_mod_blk_text(ModKind::Hangar, &mod_id, &entry_blk)
                                .ok()
                        } else {
                            None
                        };
                        Ok((details, refreshed_text))
                    })
                })
                .await;

            let _ = weak.update_in(cx, |view, window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                match res {
                    Ok((details, refreshed_text)) => {
                        let new_size = view
                            .store
                            .read(cx)
                            .manage_snapshot()
                            .hangars
                            .items
                            .iter()
                            .find(|i| {
                                view.resource_detail_session
                                    .as_ref()
                                    .is_some_and(|s| s.mod_id == i.record.id)
                            })
                            .map(|i| i.record.byte_size);
                        if let Some(text) = refreshed_text {
                            if let Some(ed) = &view.resource_blk_editor {
                                ed.update(cx, |e, cx| e.set_value(text.clone(), window, cx));
                            }
                            if let Some(s) = view.resource_detail_session.as_mut() {
                                s.blk_editor_baseline = text;
                            }
                        }
                        if let Some(s) = view.resource_detail_session.as_mut() {
                            s.kind = ResourceDetailKind::Hangar(details);
                            if let Some(sz) = new_size {
                                s.byte_size = sz;
                            }
                            s.saving = false;
                        }
                        on_toast(
                            rust_i18n::t!("manage.resource_detail.hangar_tweaks_saved_toast")
                                .into_owned()
                                .into(),
                            window,
                            cx,
                        );
                    }
                    Err(err) => {
                        if let Some(s) = view.resource_detail_session.as_mut() {
                            s.saving = false;
                        }
                        on_toast(format_core_error(&err).into(), window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_hangar_blk_editor(
        &mut self,
        is_locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sess) = self.resource_detail_session.as_mut() else {
            return;
        };
        if sess.blk_editor_open {
            sess.blk_editor_open = false;
            sess.blk_editor_error = None;
            self.resource_blk_editor = None;
            cx.notify();
            return;
        }
        let ResourceDetailKind::Hangar(ref h) = sess.kind else {
            return;
        };
        if sess.blk_editor_loading {
            return;
        }
        let mod_id = sess.mod_id.clone();
        let entry_blk = h.entry_blk.clone();
        sess.blk_editor_loading = true;
        sess.blk_editor_error = None;
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let on_toast = Rc::clone(&self.callbacks.on_toast);

        cx.spawn_in(window, async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let guard = core.lock().expect("WingmanCore mutex poisoned");
                    guard
                        .read_mod_blk_text(ModKind::Hangar, &mod_id, &entry_blk)
                        .map_err(Box::new)
                })
                .await;

            let _ = weak.update_in(cx, |view, window, cx| match res {
                Ok(text) => {
                    let editor = create_editor_state(
                        EditorLanguage::Blk,
                        text.clone(),
                        is_locked,
                        window,
                        cx,
                    );
                    view.resource_blk_editor = Some(editor);
                    if let Some(s) = view.resource_detail_session.as_mut() {
                        s.blk_editor_baseline = text;
                        s.blk_editor_open = true;
                        s.blk_editor_loading = false;
                        s.blk_editor_error = None;
                    }
                    cx.notify();
                }
                Err(err) => {
                    if let Some(s) = view.resource_detail_session.as_mut() {
                        s.blk_editor_loading = false;
                    }
                    on_toast(format_core_error(&err).into(), window, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn save_hangar_blk_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.resource_blk_editor.as_ref() else {
            return;
        };
        let content = editor.read(cx).text().to_string();
        let Some(sess) = self.resource_detail_session.as_mut() else {
            return;
        };
        let ResourceDetailKind::Hangar(ref h) = sess.kind else {
            return;
        };
        if sess.blk_editor_saving {
            return;
        }
        let mod_id = sess.mod_id.clone();
        let entry_blk = h.entry_blk.clone();
        sess.blk_editor_saving = true;
        sess.blk_editor_error = None;
        cx.notify();

        let (core, manage_playset_id) = {
            let s = self.store.read(cx);
            (s.core_handle(), s.manage_playset_id().map(str::to_owned))
        };
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let content_for_bg = content.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    lock_and_run_for_manage(&core, manage_playset_id.clone(), |c| {
                        c.save_mod_blk_text(ModKind::Hangar, &mod_id, &entry_blk, &content_for_bg)
                            .map_err(Box::new)?;
                        c.inspect_hangar(&mod_id, manage_playset_id.as_deref())
                            .map_err(Box::new)
                    })
                })
                .await;

            let _ = weak.update_in(cx, |view, window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                match res {
                    Ok(details) => {
                        let tweaks = extract_hangar_tweak_values(&content);
                        view.apply_hangar_tweak_inputs(&tweaks, window, cx);
                        let new_size = view
                            .store
                            .read(cx)
                            .manage_snapshot()
                            .hangars
                            .items
                            .iter()
                            .find(|i| {
                                view.resource_detail_session
                                    .as_ref()
                                    .is_some_and(|s| s.mod_id == i.record.id)
                            })
                            .map(|i| i.record.byte_size);
                        if let Some(s) = view.resource_detail_session.as_mut() {
                            s.kind = ResourceDetailKind::Hangar(details);
                            if let Some(sz) = new_size {
                                s.byte_size = sz;
                            }
                            s.blk_editor_baseline = content;
                            s.blk_editor_saving = false;
                            s.blk_editor_error = None;
                        }
                        on_toast(
                            rust_i18n::t!("manage.resource_detail.blk_saved_toast")
                                .into_owned()
                                .into(),
                            window,
                            cx,
                        );
                    }
                    Err(err) => {
                        if let Some(s) = view.resource_detail_session.as_mut() {
                            s.blk_editor_saving = false;
                            s.blk_editor_error = Some(format_core_error(&err).into());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_mission_vehicle_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(sess) = self.resource_detail_session.as_mut() {
            sess.vehicle_picker_open = !sess.vehicle_picker_open;
            self.mission_vehicle_search_input.update(cx, |input, cx| {
                input.set_value("", window, cx);
            });
            cx.notify();
        }
    }

    fn replace_mission_player_vehicle_detail(
        &mut self,
        new_unit_class: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let trimmed = new_unit_class.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        let Some(sess) = self.resource_detail_session.as_mut() else {
            return;
        };
        let ResourceDetailKind::Mission(ref m) = sess.kind else {
            return;
        };
        let Some(blk_rel) = m.mission_blks.first().cloned() else {
            return;
        };
        if sess.saving {
            return;
        }
        let mod_id = sess.mod_id.clone();
        sess.saving = true;
        cx.notify();

        let (core, manage_playset_id) = {
            let s = self.store.read(cx);
            (s.core_handle(), s.manage_playset_id().map(str::to_owned))
        };
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let unit_for_bg = trimmed.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let (res, active_snap, manage_snap) = cx
                .background_executor()
                .spawn(async move {
                    lock_and_run_for_manage(&core, manage_playset_id.clone(), |c| {
                        c.replace_mission_player_vehicle(&mod_id, &blk_rel, &unit_for_bg)
                            .map_err(Box::new)?;
                        c.inspect_mission(&mod_id, manage_playset_id.as_deref())
                            .map_err(Box::new)
                    })
                })
                .await;

            let _ = weak.update_in(cx, |view, window, cx| {
                store.update(cx, |s, cx| s.apply_snapshots(active_snap, manage_snap, cx));
                match res {
                    Ok(details) => {
                        let vehicle_label = localized_vehicle_name(
                            &view.store.read(cx).manage_snapshot().overview.vehicle_names,
                            &trimmed,
                        );
                        let new_size = view
                            .store
                            .read(cx)
                            .manage_snapshot()
                            .missions
                            .items
                            .iter()
                            .find(|i| {
                                view.resource_detail_session
                                    .as_ref()
                                    .is_some_and(|s| s.mod_id == i.record.id)
                            })
                            .map(|i| i.record.byte_size);
                        if let Some(s) = view.resource_detail_session.as_mut() {
                            s.kind = ResourceDetailKind::Mission(details);
                            if let Some(sz) = new_size {
                                s.byte_size = sz;
                            }
                            s.vehicle_picker_open = false;
                            s.saving = false;
                        }
                        view.mission_vehicle_search_input.update(cx, |input, cx| {
                            input.set_value("", window, cx);
                        });
                        on_toast(
                            rust_i18n::t!(
                                "manage.resource_detail.player_vehicle_replaced_toast",
                                vehicle = vehicle_label
                            )
                            .into_owned()
                            .into(),
                            window,
                            cx,
                        );
                    }
                    Err(err) => {
                        if let Some(s) = view.resource_detail_session.as_mut() {
                            s.saving = false;
                        }
                        on_toast(format_core_error(&err).into(), window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn rename_resource_detail(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let new_name = self.detail_rename_input.read(cx).value().trim().to_owned();
        if new_name.is_empty() {
            return;
        }
        let Some(sess) = self.resource_detail_session.as_mut() else {
            return;
        };
        if sess.saving || new_name == sess.display_name {
            return;
        }
        let mod_id = sess.mod_id.clone();
        let kind = sess.mod_kind();
        sess.saving = true;
        cx.notify();

        let core = self.store.read(cx).core_handle();
        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let name_for_bg = new_name.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let (res, snap) = cx
                .background_executor()
                .spawn(async move { rename_mod_on_core(&core, kind, &mod_id, &name_for_bg) })
                .await;

            let _ = weak.update_in(cx, |view, window, cx| {
                store.update(cx, |s, cx| s.apply_snapshot(snap, cx));
                match res {
                    Ok(_) => {
                        if let Some(s) = view.resource_detail_session.as_mut() {
                            s.saving = false;
                            s.display_name = new_name.clone();
                        }
                        on_toast(
                            rust_i18n::t!("manage.renamed_toast", name = new_name)
                                .into_owned()
                                .into(),
                            window,
                            cx,
                        );
                    }
                    Err(err) => {
                        if let Some(s) = view.resource_detail_session.as_mut() {
                            s.saving = false;
                        }
                        on_toast(format_core_error(&err).into(), window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens the full-width Import Pack Diff Review workspace inside the Localization view.
    pub fn open_loc_diff_preview(
        &mut self,
        preview: LocPackDiffPreview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.category = ManageCategory::Localization;
        self.localization.update(cx, |loc, cx| {
            loc.open_diff_preview(preview, window, cx);
        });
        cx.notify();
    }

    /// Notifies [`LocalizationView`] that [`AppStore`] changed.
    ///
    /// Does NOT unconditionally clear cached search results — `LocalizationView`'s `QueryCacheKey`
    /// tracks `(revision, playset_id)` so transient store updates (such as busy messages) never
    /// trigger redundant full-catalog rescans.
    pub fn notify_localization(&mut self, cx: &mut Context<Self>) {
        self.localization.update(cx, |_loc, cx| {
            cx.notify();
        });
    }

    fn clear_sound_drag(&mut self) {
        self.drag_sound_id = None;
        self.drag_sound_name = None;
        self.drag_original_order = None;
        self.drag_preview_order = None;
        self.drag_source_width = None;
        self.sound_slide_anims.clear();
    }

    fn record_sound_slide_anims(
        &mut self,
        old_order: &[String],
        new_order: &[String],
        dragged_id: &str,
    ) {
        let offsets = compute_sound_slide_offsets(old_order, new_order, dragged_id);
        if offsets.is_empty() {
            return;
        }
        self.sound_slide_gen = self.sound_slide_gen.wrapping_add(1);
        let generation = self.sound_slide_gen;
        for (mod_id, start_dy) in offsets {
            self.sound_slide_anims
                .insert(mod_id, (start_dy, generation));
        }
        self.sound_slide_anims.remove(dragged_id);
    }

    fn begin_sound_drag(
        &mut self,
        mod_id: String,
        name: String,
        enabled_ids: Vec<String>,
        row_width: Option<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.drag_sound_id = Some(mod_id);
        self.drag_sound_name = Some(name);
        self.drag_original_order = Some(enabled_ids.clone());
        self.drag_preview_order = Some(enabled_ids);
        self.drag_source_width = row_width;
        self.pending_reorder = None;
        self.sound_slide_anims.clear();
        cx.notify();
    }

    fn handle_sound_drag_move(
        &mut self,
        dragged_id: &str,
        target_slot: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        if self.drag_sound_id.as_deref() != Some(dragged_id) {
            return;
        }
        match target_slot {
            Some(slot) => {
                let mut next_orders = None;
                if let Some(preview) = self.drag_preview_order.as_mut() {
                    let old_order = preview.clone();
                    if apply_live_sound_reorder(preview, dragged_id, slot) {
                        next_orders = Some((old_order, preview.clone()));
                    }
                }
                if let Some((old_order, new_order)) = next_orders {
                    self.record_sound_slide_anims(&old_order, &new_order, dragged_id);
                    cx.notify();
                }
            }
            None => {
                // Cursor moved into the disabled-sounds section: revert preview back to original
                // order so dragging onto disabled rows visually rejects and never commits.
                let mut reverted_orders = None;
                if let (Some(orig), Some(preview)) = (
                    self.drag_original_order.as_ref(),
                    self.drag_preview_order.as_mut(),
                ) && preview != orig
                {
                    let old_order = preview.clone();
                    *preview = orig.clone();
                    reverted_orders = Some((old_order, preview.clone()));
                }
                if let Some((old_order, new_order)) = reverted_orders {
                    self.record_sound_slide_anims(&old_order, &new_order, dragged_id);
                    cx.notify();
                }
            }
        }
    }

    fn finish_sound_drag(
        &mut self,
        snap_revision: u64,
        manage_playset_id: Option<String>,
        defer_commit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mod_id) = self.drag_sound_id.take() else {
            self.clear_sound_drag();
            return;
        };
        let name = self.drag_sound_name.take().unwrap_or_default();
        let orig_order = self.drag_original_order.take();
        let preview_order = self.drag_preview_order.take();
        self.drag_source_width = None;
        self.sound_slide_anims.clear();

        if let (Some(orig), Some(preview)) = (orig_order, preview_order)
            && let (Some(orig_idx), Some(final_idx)) = (
                orig.iter().position(|id| id == &mod_id),
                preview.iter().position(|id| id == &mod_id),
            )
            && orig_idx != final_idx
        {
            self.pending_reorder = Some((snap_revision, manage_playset_id, preview));
            let on_reorder = Rc::clone(&self.callbacks.on_reorder_sound);
            if defer_commit {
                window.defer(cx, move |window, cx| {
                    on_reorder(mod_id, name, final_idx, window, cx);
                });
            } else {
                on_reorder(mod_id, name, final_idx, window, cx);
            }
        }

        if !defer_commit {
            cx.notify();
        }
    }

    /// Programmatically switches the active top category (e.g. from Home summary cards or import).
    pub fn set_category(&mut self, category: ManageCategory, cx: &mut Context<Self>) {
        if self.category != category {
            self.category = category;
            self.filter = StatusFilter::All;
            self.tag_filter = None;
            self.sound_locale_filter = None;
            self.vehicle_filter = None;
            self.multi_select_mode = false;
            self.selected_ids.clear();
            self.batch_tag_open = false;
            self.sight_detail_session = None;
            self.skin_detail_session = None;
            self.sound_detail_session = None;
            self.resource_detail_session = None;
            self.resource_blk_editor = None;
            self.detail_url_editing = false;
            self.lightbox_preview = None;
            self.sight_reticle_lightbox_open = false;
            self.sight_geometry_req_gen = self.sight_geometry_req_gen.wrapping_add(1);
            self.close_sheets_pending = true;
            self.scroll.set_offset(gpui::Point::default());
            self.reset_grid_scroll();
            self.clear_sound_drag();
            self.pending_reorder = None;
            cx.notify();
        }
    }

    /// Connected Material 3 pill `ButtonGroup` with spring sliding indicator (left-aligned).
    fn render_category_switcher(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let weak = cx.entity().downgrade();
        let items = [
            ButtonGroupItem::new(
                ManageCategory::Skins.as_id(),
                rust_i18n::t!("manage.tabs.skins").into_owned(),
            ),
            ButtonGroupItem::new(
                ManageCategory::Sounds.as_id(),
                rust_i18n::t!("manage.tabs.sounds").into_owned(),
            ),
            ButtonGroupItem::new(
                ManageCategory::Sights.as_id(),
                rust_i18n::t!("manage.tabs.sights").into_owned(),
            ),
            ButtonGroupItem::new(
                ManageCategory::Localization.as_id(),
                rust_i18n::t!("manage.tabs.localization").into_owned(),
            ),
            ButtonGroupItem::new(
                ManageCategory::Hangars.as_id(),
                rust_i18n::t!("manage.tabs.hangars").into_owned(),
            ),
            ButtonGroupItem::new(
                ManageCategory::Missions.as_id(),
                rust_i18n::t!("manage.tabs.missions").into_owned(),
            ),
        ];

        let group = ButtonGroup::connected(
            "manage-category-group",
            rust_i18n::t!("manage.tabs.landmark").into_owned(),
            items,
        )
        .size(ControlSize::Small)
        .width(ButtonGroupWidth::FitContent)
        .sliding_indicator(true)
        .selection(
            ButtonGroupSelection::SingleRequired,
            [SharedString::from(self.category.as_id())],
        )
        .on_change(move |selection, window, cx| {
            if let Some(first) = selection.into_iter().next()
                && let Some(next) = ManageCategory::from_id(first.as_ref())
            {
                let _ = weak.update(cx, |view, cx| {
                    if view.category != next {
                        view.close_all_detail_sheets(window, cx);
                        view.category = next;
                        view.filter = StatusFilter::All;
                        view.tag_filter = None;
                        view.sound_locale_filter = None;
                        view.vehicle_filter = None;
                        view.multi_select_mode = false;
                        view.selected_ids.clear();
                        view.batch_tag_open = false;
                        view.scroll.set_offset(gpui::Point::default());
                        view.reset_grid_scroll();
                        view.search_input.update(cx, |input, cx| {
                            input.set_value("", window, cx);
                        });
                        view.clear_sound_drag();
                        view.pending_reorder = None;
                        cx.notify();
                    }
                });
            }
        });

        div()
            .flex_none()
            .max_w_full()
            .p(px(4.))
            .rounded_full()
            .bg(role_color(ColorRole::SurfaceContainerHigh, window, cx))
            .child(group)
    }

    fn render_filter_bar(
        &self,
        can_adopt: bool,
        total_count: usize,
        enabled_count: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let weak_all = cx.entity().downgrade();
        let weak_on = cx.entity().downgrade();
        let weak_off = cx.entity().downgrade();
        let weak_map = cx.entity().downgrade();
        let disabled_count = total_count.saturating_sub(enabled_count);

        let all_label = if total_count > 0 {
            format!("{} {total_count}", rust_i18n::t!("manage.filter.all"))
        } else {
            rust_i18n::t!("manage.filter.all").into_owned()
        };
        let enabled_label = if total_count > 0 {
            format!("{} {enabled_count}", rust_i18n::t!("manage.filter.enabled"))
        } else {
            rust_i18n::t!("manage.filter.enabled").into_owned()
        };
        let disabled_label = if total_count > 0 {
            format!(
                "{} {disabled_count}",
                rust_i18n::t!("manage.filter.disabled")
            )
        } else {
            rust_i18n::t!("manage.filter.disabled").into_owned()
        };

        let filter_colors = ButtonColors {
            container: Some(gpui::transparent_black()),
            content: Some(role_color(ColorRole::OnSurfaceVariant, window, cx)),
            checked_container: Some(role_color(ColorRole::PrimaryContainer, window, cx)),
            checked_content: Some(role_color(ColorRole::OnPrimaryContainer, window, cx)),
            ..ButtonColors::default()
        };
        let filter_padding = LogicalEdges::new(0., 10., 0., 10.);

        let make_filter_btn = |id: &'static str,
                               label: String,
                               selected: bool,
                               target: StatusFilter,
                               weak: gpui::WeakEntity<Self>| {
            ToggleButton::tonal(id, label, selected)
                .size(ControlSize::ExtraSmall)
                .height(px(TOOLBAR_CONTROL_HEIGHT_PX))
                .shape(ButtonShape::Square)
                .content_padding(filter_padding)
                .colors(filter_colors)
                .on_change(move |_, _, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        if view.filter != target {
                            view.filter = target;
                            view.clear_sound_drag();
                            view.reset_grid_scroll();
                            cx.notify();
                        }
                    });
                })
        };

        let on_files_primary = Rc::clone(&self.callbacks.on_import_files);
        let on_files_menu = Rc::clone(&self.callbacks.on_import_files);
        let on_folder_menu = Rc::clone(&self.callbacks.on_import_folder);

        let mut import_menu_items = vec![
            MenuItem::new(
                "manage-import-files",
                rust_i18n::t!("manage.import_files").into_owned(),
            )
            .leading(|| symbol_icon(Symbol::UPLOAD_FILE).size(px(18.)))
            .on_activate(move |window, cx| on_files_menu(window, cx)),
            MenuItem::new(
                "manage-import-folder",
                rust_i18n::t!("manage.import_folder").into_owned(),
            )
            .leading(|| symbol_icon(Symbol::DRIVE_FOLDER_UPLOAD).size(px(18.)))
            .on_activate(move |window, cx| on_folder_menu(window, cx)),
        ];

        if can_adopt {
            let (item_id, label, filter_kind) = match self.category {
                ManageCategory::Skins => (
                    "manage-adopt-skins",
                    rust_i18n::t!("manage.adopt_skins").into_owned(),
                    ModKind::Skin,
                ),
                ManageCategory::Sights => (
                    "manage-adopt-sights",
                    rust_i18n::t!("manage.adopt_sights").into_owned(),
                    ModKind::Sight,
                ),
                ManageCategory::Sounds => (
                    "manage-adopt-sounds",
                    rust_i18n::t!("manage.adopt_sounds").into_owned(),
                    ModKind::Sound,
                ),
                ManageCategory::Hangars => (
                    "manage-adopt-hangars",
                    rust_i18n::t!("manage.adopt_hangars").into_owned(),
                    ModKind::Hangar,
                ),
                ManageCategory::Missions => (
                    "manage-adopt-missions",
                    rust_i18n::t!("manage.adopt_missions").into_owned(),
                    ModKind::Mission,
                ),
                ManageCategory::Localization => (
                    "manage-adopt-localization",
                    rust_i18n::t!("manage.adopt_localization").into_owned(),
                    ModKind::Localization,
                ),
            };
            let on_adopt_cat = Rc::clone(&self.callbacks.on_adopt_local);
            let on_adopt_all = Rc::clone(&self.callbacks.on_adopt_local);
            import_menu_items.push(MenuItem::divider("manage-import-divider"));
            import_menu_items.push(
                MenuItem::new(item_id, label)
                    .leading(|| symbol_icon(Symbol::FOLDER_OPEN).size(px(18.)))
                    .on_activate(move |window, cx| on_adopt_cat(Some(filter_kind), window, cx)),
            );
            import_menu_items.push(
                MenuItem::new(
                    "manage-adopt-all",
                    rust_i18n::t!("manage.adopt_all").into_owned(),
                )
                .leading(|| symbol_icon(Symbol::SEARCH).size(px(18.)))
                .on_activate(move |window, cx| on_adopt_all(None, window, cx)),
            );
        }

        let is_sounds = self.category == ManageCategory::Sounds;
        let can_select = supports_multi_select(self.category);
        let weak_fav = cx.entity().downgrade();
        let weak_sort = cx.entity().downgrade();
        let weak_select = cx.entity().downgrade();
        let fav_active = self.favorites_only;
        let star_color = warning_dot_color(window, cx);
        let fav_label = rust_i18n::t!("detail_ux.filter_favorites").into_owned();
        let fav_icon = if fav_active {
            symbol_icon_filled(Symbol::STAR)
                .size(px(18.))
                .color_override(star_color)
        } else {
            symbol_icon(Symbol::STAR).size(px(18.))
        };
        let fav_btn = Tooltip::plain(
            "filter-favorites-tip",
            if fav_active {
                IconButton::tonal("filter-favorites", fav_label.clone(), fav_icon)
                    .size(ControlSize::ExtraSmall)
                    .shape(ButtonShape::Square)
                    .on_activate(move |_, cx| {
                        let _ = weak_fav.update(cx, |view, cx| {
                            view.favorites_only = !view.favorites_only;
                            view.clear_sound_drag();
                            view.reset_grid_scroll();
                            cx.notify();
                        });
                    })
            } else {
                IconButton::standard("filter-favorites", fav_label.clone(), fav_icon)
                    .size(ControlSize::ExtraSmall)
                    .shape(ButtonShape::Square)
                    .on_activate(move |_, cx| {
                        let _ = weak_fav.update(cx, |view, cx| {
                            view.favorites_only = !view.favorites_only;
                            view.clear_sound_drag();
                            view.reset_grid_scroll();
                            cx.notify();
                        });
                    })
            },
            fav_label,
        );

        let sort_tip = format!(
            "{}: {}",
            rust_i18n::t!("detail_ux.sort_tooltip"),
            self.sort_order.label()
        );
        let sort_btn = Tooltip::plain(
            "manage-sort-tip",
            IconButton::standard(
                "manage-sort-cycle",
                sort_tip.clone(),
                symbol_icon(Symbol::SORT).size(px(18.)),
            )
            .size(ControlSize::ExtraSmall)
            .shape(ButtonShape::Square)
            .on_activate(move |_, cx| {
                let _ = weak_sort.update(cx, |view, cx| {
                    view.sort_order = view.sort_order.next();
                    view.reset_grid_scroll();
                    cx.notify();
                });
            }),
            sort_tip,
        );

        let select_active = self.multi_select_mode;
        let select_label = if select_active {
            rust_i18n::t!("detail_ux.select_done").into_owned()
        } else {
            rust_i18n::t!("detail_ux.select_mode").into_owned()
        };
        let select_icon = symbol_icon(if select_active {
            Symbol::CHECK
        } else {
            Symbol::CHECK_BOX
        })
        .size(px(18.));
        let select_btn = Tooltip::plain(
            "manage-select-tip",
            if select_active {
                IconButton::tonal("manage-select-toggle", select_label.clone(), select_icon)
                    .size(ControlSize::ExtraSmall)
                    .shape(ButtonShape::Square)
                    .on_activate(move |_, cx| {
                        let _ = weak_select.update(cx, |view, cx| {
                            view.multi_select_mode = !view.multi_select_mode;
                            if !view.multi_select_mode {
                                view.selected_ids.clear();
                                view.batch_tag_open = false;
                            }
                            cx.notify();
                        });
                    })
            } else {
                IconButton::standard("manage-select-toggle", select_label.clone(), select_icon)
                    .size(ControlSize::ExtraSmall)
                    .shape(ButtonShape::Square)
                    .on_activate(move |_, cx| {
                        let _ = weak_select.update(cx, |view, cx| {
                            view.multi_select_mode = !view.multi_select_mode;
                            if !view.multi_select_mode {
                                view.selected_ids.clear();
                                view.batch_tag_open = false;
                            }
                            cx.notify();
                        });
                    })
            },
            select_label,
        );

        let search_field = render_toolbar_search_field(
            "manage-search-input",
            "manage-search-clear",
            rust_i18n::t!("manage.search_label").into_owned(),
            rust_i18n::t!("manage.search_placeholder").into_owned(),
            &self.search_input,
            TOOLBAR_CONTROL_HEIGHT_PX,
            None,
            window,
            cx,
        );

        let divider_color = role_color(ColorRole::OutlineVariant, window, cx);

        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(4.))
                    .child(make_filter_btn(
                        "filter-all",
                        all_label,
                        self.filter == StatusFilter::All,
                        StatusFilter::All,
                        weak_all,
                    ))
                    .child(make_filter_btn(
                        "filter-enabled",
                        enabled_label,
                        self.filter == StatusFilter::Enabled,
                        StatusFilter::Enabled,
                        weak_on,
                    ))
                    .child(make_filter_btn(
                        "filter-disabled",
                        disabled_label,
                        self.filter == StatusFilter::Disabled,
                        StatusFilter::Disabled,
                        weak_off,
                    ))
                    .child(
                        div()
                            .w(px(1.))
                            .h(px(16.))
                            .mx(px(4.))
                            .bg(divider_color)
                            .flex_shrink_0(),
                    )
                    .child(fav_btn),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(div().w(px(188.)).child(search_field))
                    .when(!is_sounds, |row| row.child(sort_btn))
                    .when(can_select, |row| row.child(select_btn))
                    .when(is_sounds, |row| {
                        row.child(
                            Button::tonal(
                                "manage-sound-effective-map",
                                rust_i18n::t!("manage.sound_detail.effective_map_btn").into_owned(),
                            )
                            .size(ControlSize::ExtraSmall)
                            .height(px(TOOLBAR_CONTROL_HEIGHT_PX))
                            .leading_icon(symbol_icon(Symbol::GRAPHIC_EQ).size(px(16.)))
                            .on_activate(move |window, cx| {
                                let _ = weak_map.update(cx, |view, cx| {
                                    view.close_all_detail_sheets(window, cx);
                                    view.sound_effective_sheet
                                        .update(cx, |d, cx| d.open(window, cx));
                                    cx.notify();
                                });
                            }),
                        )
                    })
                    .child(
                        div().pl(px(2.)).child(
                            SplitButton::new(
                                "manage-import-split",
                                rust_i18n::t!("manage.import_action").into_owned(),
                                rust_i18n::t!("manage.import_more_label").into_owned(),
                                import_menu_items,
                            )
                            .variant(ButtonVariant::Filled)
                            .size(ControlSize::ExtraSmall)
                            .height(px(TOOLBAR_CONTROL_HEIGHT_PX))
                            .menu_anchor(Anchor::TopRight)
                            .leading_icon(symbol_icon(Symbol::UPLOAD).size(px(16.)))
                            .on_activate(move |window, cx| on_files_primary(window, cx)),
                        ),
                    ),
            )
    }

    fn render_secondary_filter_strip(
        &self,
        available_tags: &[String],
        sound_locales: &[String],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let active_vehicle = (self.category == ManageCategory::Skins)
            .then_some(self.vehicle_filter.as_ref())
            .flatten();
        if available_tags.is_empty() && sound_locales.is_empty() && active_vehicle.is_none() {
            return None;
        }

        let mut row = div().w_full().flex().items_center().flex_wrap().gap(px(6.));

        for (idx, locale) in sound_locales.iter().enumerate() {
            let selected = self
                .sound_locale_filter
                .as_deref()
                .is_some_and(|active| active.eq_ignore_ascii_case(locale));
            let weak_loc = cx.entity().downgrade();
            let loc_val = locale.clone();
            row = row.child(
                Chip::filter(
                    SharedString::from(format!("manage-sound-locale-chip-{idx}")),
                    locale.to_ascii_uppercase(),
                )
                .tonal(true)
                .selected(selected)
                .on_change(move |_, _, cx| {
                    let _ = weak_loc.update(cx, |view, cx| {
                        if view
                            .sound_locale_filter
                            .as_deref()
                            .is_some_and(|cur| cur.eq_ignore_ascii_case(&loc_val))
                        {
                            view.sound_locale_filter = None;
                        } else {
                            view.sound_locale_filter = Some(loc_val.clone());
                        }
                        view.clear_sound_drag();
                        cx.notify();
                    });
                }),
            );
        }

        if let Some(vehicle) = active_vehicle {
            let weak_clear = cx.entity().downgrade();
            let pill_bg = role_color(ColorRole::PrimaryContainer, window, cx);
            let pill_fg = role_color(ColorRole::OnPrimaryContainer, window, cx);
            let clear_a11y = rust_i18n::t!("detail_ux.filter_vehicle_clear").into_owned();
            row = row.child(
                gpui_base::Button::new("manage-active-vehicle-filter")
                    .role(Role::Button)
                    .accessibility_label(clear_a11y)
                    .px(px(10.))
                    .py(px(5.))
                    .rounded_full()
                    .bg(pill_bg)
                    .text_color(pill_fg)
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        let _ = weak_clear.update(cx, |view, cx| {
                            view.vehicle_filter = None;
                            view.reset_grid_scroll();
                            cx.notify();
                        });
                    })
                    .child(Text::label_medium(vehicle.clone()).color_override(pill_fg))
                    .child(
                        symbol_icon(Symbol::CLOSE)
                            .size(px(14.))
                            .color_override(pill_fg),
                    ),
            );
        }

        for (idx, tag) in available_tags.iter().enumerate() {
            let selected = self
                .tag_filter
                .as_deref()
                .is_some_and(|active| active.eq_ignore_ascii_case(tag));
            let weak_tag = cx.entity().downgrade();
            let tag_val = tag.clone();
            row = row.child(
                Chip::filter(
                    SharedString::from(format!("manage-tag-chip-{idx}")),
                    tag.clone(),
                )
                .tonal(true)
                .selected(selected)
                .on_change(move |_, _, cx| {
                    let _ = weak_tag.update(cx, |view, cx| {
                        if view
                            .tag_filter
                            .as_deref()
                            .is_some_and(|cur| cur.eq_ignore_ascii_case(&tag_val))
                        {
                            view.tag_filter = None;
                        } else {
                            view.tag_filter = Some(tag_val.clone());
                        }
                        view.clear_sound_drag();
                        view.reset_grid_scroll();
                        cx.notify();
                    });
                }),
            );
        }

        Some(row.into_any_element())
    }

    /// Shared WT Live-style `4:5` portrait poster grid card ensuring 100% identical fixed height
    /// (`462px` inner, `280 × 350px` full-bleed `4:5` preview at default 3-column desktop widths)
    /// across Skins, Sights, Hangars, and Missions:
    /// 1. Top header (`40px`, `px(12.)`): optional compact multi-select checkbox + single-line title
    ///    + quick Favorite Star toggle
    /// 2. Full-bleed edge-to-edge `4:5` vertical preview frame (`350px`, always reserved):
    ///    portrait/square (`w/h <= 1.15`) uses `ObjectFit::Cover`, landscape (`w/h > 1.15`) uses
    ///    `ObjectFit::Contain` on subtle `SurfaceContainerHighest` backing, or calm category icon +
    ///    `"No preview"`
    /// 3. Single-line info row (`28px`, `px(12.)`): localized vehicles / scope / primary `.blk`
    /// 4. Footer bar (`44px`, `px(12.)`, subtle top divider): size pill on left; Reveal, Delete, and
    ///    Switch/Radio on right
    ///
    /// Clicking anywhere on the card body (and invoking the `Role::Button` preview trigger via
    /// keyboard or UIA) opens the scoped Detail `SideSheet` (or toggles multi-selection when in
    /// multi-select mode / `Ctrl+Click`).
    #[allow(clippy::too_many_arguments)]
    fn render_grid_card(
        &self,
        card_id: SharedString,
        kind: ModKind,
        mod_id: &str,
        title: String,
        subtitle: Option<String>,
        subtitle_monospace: bool,
        preview_path: Option<PathBuf>,
        preview_dimensions: Option<[u32; 2]>,
        placeholder_symbol: Symbol,
        favorite: bool,
        selectable: bool,
        has_conflict: bool,
        badges: Vec<AnyElement>,
        controls: impl IntoElement,
        on_card_click: Option<ManageActionFn>,
        enabled: bool,
        preview_height_px: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_selected = selectable && self.selected_ids.contains(mod_id);
        let card_bg = if is_selected {
            role_color(ColorRole::SecondaryContainer, window, cx)
        } else {
            card_container_color(enabled, window, cx)
        };
        let title_role = if is_selected {
            ColorRole::OnSecondaryContainer
        } else if enabled {
            ColorRole::OnSurface
        } else {
            ColorRole::OnSurfaceVariant
        };
        let show_checkbox = selectable && self.multi_select_mode;
        let star_color = warning_dot_color(window, cx);
        let muted_icon = role_color(ColorRole::OnSurfaceVariant, window, cx).opacity(0.62);
        let footer_divider = role_color(ColorRole::OutlineVariant, window, cx).opacity(0.45);

        let badge_row = div()
            .flex()
            .items_center()
            .flex_nowrap()
            .gap(px(6.))
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .children(badges);

        let body_id = SharedString::from(format!("{card_id}-body"));
        let subtitle_id = SharedString::from(format!("{card_id}-subtitle"));
        let group_name = SharedString::from(format!("{card_id}-grp"));
        let weak_sel = cx.entity().downgrade();
        let mod_id_click = mod_id.to_owned();
        let in_multi_select = show_checkbox;

        let weak_fav = cx.entity().downgrade();
        let mod_id_fav = mod_id.to_owned();
        let fav_tip = if favorite {
            rust_i18n::t!("detail_ux.favorite_remove").into_owned()
        } else {
            rust_i18n::t!("detail_ux.favorite_add").into_owned()
        };
        let fav_icon = if favorite {
            symbol_icon_filled(Symbol::STAR).color_override(star_color)
        } else {
            symbol_icon(Symbol::STAR)
        };
        let fav_button = div()
            .relative()
            .w(px(28.))
            .h(px(28.))
            .flex_shrink_0()
            .when(!favorite, |d| {
                d.opacity(0.48)
                    .group_hover(group_name.clone(), |s| s.opacity(1.0))
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Tooltip::plain(
                        SharedString::from(format!("tip-{card_id}-fav")),
                        IconButton::standard(
                            SharedString::from(format!("{card_id}-fav")),
                            fav_tip.clone(),
                            fav_icon,
                        )
                        .size(ControlSize::ExtraSmall)
                        .on_activate(move |window, cx| {
                            let _ = weak_fav.update(cx, |view, cx| {
                                view.toggle_mod_favorite(
                                    kind,
                                    mod_id_fav.clone(),
                                    !favorite,
                                    window,
                                    cx,
                                );
                            });
                        }),
                        fav_tip,
                    )),
            );

        let top_row = div()
            .w_full()
            .h(px(GRID_CARD_HEADER_HEIGHT_PX))
            .px(px(12.))
            .py(px(6.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.))
            .min_w_0()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when(show_checkbox, |row| {
                        let weak_cb = cx.entity().downgrade();
                        let mod_id_cb = mod_id.to_owned();
                        row.child(
                            div()
                                .relative()
                                .w(px(24.))
                                .h(px(20.))
                                .flex_shrink_0()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            Checkbox::new(
                                                SharedString::from(format!("{card_id}-select")),
                                                title.clone(),
                                                CheckboxState::from(is_selected),
                                            )
                                            .show_label(false)
                                            .on_change(move |_, _, cx| {
                                                let _ = weak_cb.update(cx, |view, cx| {
                                                    view.toggle_card_selection(
                                                        mod_id_cb.clone(),
                                                        false,
                                                        cx,
                                                    );
                                                });
                                            }),
                                        ),
                                ),
                        )
                    })
                    .when(has_conflict, |row| {
                        row.child(
                            div()
                                .id(SharedString::from(format!("{card_id}-conflict-dot")))
                                .size(px(7.))
                                .rounded_full()
                                .bg(star_color)
                                .flex_shrink_0()
                                .test_support(),
                        )
                    })
                    .child(
                        div().flex_1().min_w_0().child(
                            Text::title_small(title.clone())
                                .color(title_role)
                                .truncate_to_container(),
                        ),
                    ),
            )
            .child(fav_button);

        let open_a11y = match kind {
            ModKind::Skin => {
                rust_i18n::t!("manage.skin_details_btn_label", name = title).into_owned()
            }
            ModKind::Sight => {
                rust_i18n::t!("manage.sight_details_btn_label", name = title).into_owned()
            }
            ModKind::Hangar => {
                rust_i18n::t!("manage.hangar_details_btn_label", name = title).into_owned()
            }
            ModKind::Mission => {
                rust_i18n::t!("manage.mission_details_btn_label", name = title).into_owned()
            }
            ModKind::Sound => {
                rust_i18n::t!("manage.sound_details_btn_label", name = title).into_owned()
            }
            ModKind::Localization => title.clone(),
        };
        let weak_sel_open = weak_sel.clone();
        let mod_id_open = mod_id_click.clone();
        let on_open_click = on_card_click.clone();
        let preview_frame = gpui_base::Button::new(SharedString::from(format!("{card_id}-open")))
            .role(Role::Button)
            .accessibility_label(open_a11y)
            .w_full()
            .h(px(preview_height_px))
            .flex_shrink_0()
            .overflow_hidden()
            .bg(role_color(ColorRole::SurfaceContainerHighest, window, cx))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |event, window, cx| {
                if selectable && (in_multi_select || event.modifiers().control) {
                    let _ = weak_sel_open.update(cx, |view, cx| {
                        view.toggle_card_selection(mod_id_open.clone(), true, cx);
                    });
                } else if let Some(cb) = &on_open_click {
                    cb(window, cx);
                }
            })
            .child(match preview_path {
                Some(path) => img(path)
                    .size_full()
                    .object_fit(
                        resolve_preview_layout(preview_dimensions)
                            .object_fit
                            .to_gpui(),
                    )
                    .into_any_element(),
                None => div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .child(
                        symbol_icon(placeholder_symbol)
                            .size(px(32.))
                            .color_override(muted_icon),
                    )
                    .child(
                        Text::label_small(rust_i18n::t!("detail_ux.no_preview").into_owned())
                            .color(ColorRole::OnSurfaceVariant),
                    )
                    .into_any_element(),
            });

        let info_row = div()
            .w_full()
            .h(px(GRID_CARD_INFO_HEIGHT_PX))
            .px(px(12.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .min_w_0()
            .overflow_hidden()
            .when_some(subtitle, |row, sub| {
                row.child(
                    Text::label_medium(sub)
                        .id(subtitle_id)
                        .monospace(subtitle_monospace)
                        .color(ColorRole::OnSurfaceVariant)
                        .truncate_to_container(),
                )
            });

        let bottom_row = div()
            .w_full()
            .h(px(GRID_CARD_FOOTER_HEIGHT_PX))
            .px(px(12.))
            .flex_shrink_0()
            .border_t_1()
            .border_color(footer_divider)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .min_w_0()
            .child(badge_row)
            .child(
                div()
                    .flex_shrink_0()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(controls),
            );

        let card_inner_height_px = GRID_CARD_HEADER_HEIGHT_PX
            + preview_height_px
            + GRID_CARD_INFO_HEIGHT_PX
            + GRID_CARD_FOOTER_HEIGHT_PX;
        let body = div()
            .id(body_id)
            .group(group_name)
            .w_full()
            .h(px(card_inner_height_px))
            .flex()
            .flex_col()
            .gap(px(0.))
            .min_w_0()
            .overflow_hidden()
            .cursor_pointer()
            .test_support()
            .on_click(move |event, window, cx| {
                if selectable && (in_multi_select || event.modifiers().control) {
                    let _ = weak_sel.update(cx, |view, cx| {
                        view.toggle_card_selection(mod_id_click.clone(), true, cx);
                    });
                } else if let Some(cb) = &on_card_click {
                    cb(window, cx);
                }
            })
            .child(top_row)
            .child(preview_frame)
            .child(info_row)
            .child(bottom_row);

        Card::elevated(card_id)
            .shape(CornerRole::Large.shape())
            .content_padding(LogicalEdges::all(0.))
            .gap(px(0.))
            .colors(CardColors {
                container: Some(card_bg),
                ..CardColors::default()
            })
            .child(body)
            .into_any_element()
    }

    /// Skins Card: WT Live-style `4:5` portrait poster card with title + favorite star, full-bleed
    /// `350px` vertical preview frame, localized vehicles info line, and size + reveal/delete/switch
    /// footer. Clicking anywhere on the card opens the docked Skin Detail `SideSheet`.
    fn render_skin_card(
        &self,
        item: &SkinViewItem,
        snap_revision: u64,
        state: CardInteractionState,
        preview_height_px: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rec = &item.record;
        let effective_enabled =
            self.effective_mod_enabled(ModKind::Skin, &rec.id, item.enabled, snap_revision);
        let subtitle = if !item.vehicle_display_names.is_empty() {
            Some(item.vehicle_display_names.join(" · "))
        } else {
            (!rec.vehicle_ids.is_empty()).then(|| rec.vehicle_ids.join(" · "))
        };

        let badges = vec![
            tonal_pill_with_id(
                SharedString::from(format!("skin-size-{}", rec.id)),
                &format_bytes(rec.byte_size),
                ColorRole::SurfaceContainerHigh,
                ColorRole::OnSurfaceVariant,
                true,
                window,
                cx,
            )
            .into_any_element(),
        ];

        let group_name = SharedString::from(format!("skin-card-{}-grp", rec.id));
        let controls = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .flex_shrink_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .opacity(0.62)
                    .group_hover(group_name, |s| s.opacity(1.0))
                    .child(self.render_secondary_card_actions(
                        ModKind::Skin,
                        &rec.id,
                        &rec.display_name,
                        state,
                    )),
            )
            .child(self.render_mod_switch(
                ModKind::Skin,
                &rec.id,
                &rec.display_name,
                effective_enabled,
                state,
                cx,
            ));

        let weak_card = cx.entity().downgrade();
        let item_for_card = item.clone();
        let on_card: ManageActionFn = Rc::new(move |window, cx| {
            let _ = weak_card.update(cx, |view, cx| {
                view.open_skin_detail(item_for_card.clone(), window, cx);
            });
        });

        self.render_grid_card(
            SharedString::from(format!("skin-card-{}", rec.id)),
            ModKind::Skin,
            &rec.id,
            rec.display_name.clone(),
            subtitle,
            false,
            item.preview_path
                .clone()
                .or_else(|| item.thumb_path.clone()),
            item.preview_dimensions,
            Symbol::PALETTE,
            rec.favorite,
            true,
            false,
            badges,
            controls,
            Some(on_card),
            effective_enabled,
            preview_height_px,
            window,
            cx,
        )
    }

    /// Compact single-column Sounds row (`h(px(64.))`):
    /// - Enabled rows render at the top in vertical priority order (no 6-dot handle, no `#1`
    ///   number badge) and support whole-card floating drag with real-time live reordering
    ///   among enabled rows when the viewed playset is unlocked.
    /// - While an enabled row is being dragged, its current slot renders as a sleek dashed tonal
    ///   placeholder of identical `64px` height so the lifted card visibly floats out of its slot.
    /// - Disabled rows render below a divider with NO drag or drop handlers so disabled rows can
    ///   neither be dragged nor receive drops.
    #[allow(clippy::too_many_arguments)]
    fn render_sound_row(
        &self,
        item: &SoundViewItem,
        snap_revision: u64,
        state: CardInteractionState,
        enabled_ids_snapshot: &[String],
        enabled_position: Option<(usize, usize)>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rec = &item.record;
        let switch_enabled =
            self.effective_mod_enabled(ModKind::Sound, &rec.id, item.enabled, snap_revision);
        let is_dragged_placeholder =
            item.enabled && self.drag_sound_id.as_deref() == Some(rec.id.as_str());

        if is_dragged_placeholder {
            return div()
                .id(SharedString::from(format!("sound-placeholder-{}", rec.id)))
                .w_full()
                .h(px(SOUND_ROW_HEIGHT_PX))
                .rounded(px(12.))
                .bg(role_color(ColorRole::PrimaryContainer, window, cx).opacity(0.20))
                .border_2()
                .border_dashed()
                .border_color(role_color(ColorRole::Primary, window, cx).opacity(0.55))
                .into_any_element();
        }

        let card_bg = card_container_color(item.enabled, window, cx);
        let warn_dot = warning_dot_color(window, cx);
        let title_role = if item.enabled {
            ColorRole::OnSurface
        } else {
            ColorRole::OnSurfaceVariant
        };
        let can_drag = item.enabled && item.priority_index.is_some() && !state.is_read_only;
        let meta_line = format_bytes(rec.byte_size);
        let has_conflict = item.enabled && !item.conflicting_banks.is_empty();

        let meta_row = div()
            .flex()
            .items_center()
            .flex_nowrap()
            .gap(px(6.))
            .min_w_0()
            .overflow_hidden()
            .child(
                div().flex_shrink_0().child(
                    Text::label_medium(meta_line.clone())
                        .monospace(true)
                        .color(ColorRole::OnSurfaceVariant),
                ),
            );

        // Stop MouseDown propagation on the right-side controls so clicking Favorite / Move /
        // Reveal / Delete / Switch never initiates a card drag or opens the Detail SideSheet.
        let weak_fav = cx.entity().downgrade();
        let sound_id_fav = rec.id.clone();
        let sound_fav = rec.favorite;
        let fav_tip = if sound_fav {
            rust_i18n::t!("detail_ux.favorite_remove").into_owned()
        } else {
            rust_i18n::t!("detail_ux.favorite_add").into_owned()
        };
        let fav_icon = if sound_fav {
            symbol_icon_filled(Symbol::STAR).color_override(warn_dot)
        } else {
            symbol_icon(Symbol::STAR)
        };

        let move_controls = enabled_position
            .filter(|&(_, total)| total > 1 && !state.is_read_only)
            .map(|(idx, total)| {
                let on_reorder_up = Rc::clone(&self.callbacks.on_reorder_sound);
                let on_reorder_down = Rc::clone(&self.callbacks.on_reorder_sound);
                let id_up = rec.id.clone();
                let name_up = rec.display_name.clone();
                let id_down = rec.id.clone();
                let name_down = rec.display_name.clone();
                let up_tip = rust_i18n::t!("manage.sound_move_up").into_owned();
                let down_tip = rust_i18n::t!("manage.sound_move_down").into_owned();

                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .child(Tooltip::plain(
                        SharedString::from(format!("tip-sound-up-{}", rec.id)),
                        IconButton::standard(
                            SharedString::from(format!("sound-move-up-{}", rec.id)),
                            up_tip.clone(),
                            symbol_icon(Symbol::ARROW_UPWARD),
                        )
                        .size(ControlSize::ExtraSmall)
                        .disabled(idx == 0)
                        .on_activate(move |window, cx| {
                            if idx > 0 {
                                on_reorder_up(id_up.clone(), name_up.clone(), idx - 1, window, cx);
                            }
                        }),
                        up_tip,
                    ))
                    .child(Tooltip::plain(
                        SharedString::from(format!("tip-sound-down-{}", rec.id)),
                        IconButton::standard(
                            SharedString::from(format!("sound-move-down-{}", rec.id)),
                            down_tip.clone(),
                            symbol_icon(Symbol::ARROW_DOWNWARD),
                        )
                        .size(ControlSize::ExtraSmall)
                        .disabled(idx + 1 >= total)
                        .on_activate(move |window, cx| {
                            if idx + 1 < total {
                                on_reorder_down(
                                    id_down.clone(),
                                    name_down.clone(),
                                    idx + 1,
                                    window,
                                    cx,
                                );
                            }
                        }),
                        down_tip,
                    ))
            });

        let row_group = SharedString::from(format!("sound-row-{}-grp", rec.id));
        let fav_btn = div()
            .flex_shrink_0()
            .when(!sound_fav, |d| {
                d.opacity(0.55)
                    .group_hover(row_group.clone(), |s| s.opacity(1.0))
            })
            .child(Tooltip::plain(
                SharedString::from(format!("tip-sound-fav-{}", rec.id)),
                IconButton::standard(
                    SharedString::from(format!("sound-fav-{}", rec.id)),
                    fav_tip.clone(),
                    fav_icon,
                )
                .size(ControlSize::ExtraSmall)
                .on_activate(move |window, cx| {
                    let _ = weak_fav.update(cx, |view, cx| {
                        view.toggle_mod_favorite(
                            ModKind::Sound,
                            sound_id_fav.clone(),
                            !sound_fav,
                            window,
                            cx,
                        );
                    });
                }),
                fav_tip,
            ));

        let controls = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(4.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(fav_btn)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .opacity(0.65)
                    .group_hover(row_group.clone(), |s| s.opacity(1.0))
                    .when_some(move_controls, |row, mv| row.child(mv))
                    .child(self.render_secondary_card_actions(
                        ModKind::Sound,
                        &rec.id,
                        &rec.display_name,
                        state,
                    )),
            )
            .child(self.render_mod_switch(
                ModKind::Sound,
                &rec.id,
                &rec.display_name,
                switch_enabled,
                state,
                cx,
            ));

        let sound_thumb = item
            .thumb_path
            .as_ref()
            .or(item.preview_path.as_ref())
            .map(|path| {
                div()
                    .size(px(44.))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .flex_shrink_0()
                    .bg(role_color(ColorRole::SurfaceContainerHighest, window, cx))
                    .child(img(path.clone()).size_full().object_fit(ObjectFit::Cover))
            });

        let weak_row = cx.entity().downgrade();
        let item_for_row = item.clone();
        let sound_open_a11y =
            rust_i18n::t!("manage.sound_details_btn_label", name = rec.display_name).into_owned();
        let row_open_btn =
            gpui_base::Button::new(SharedString::from(format!("sound-row-open-{}", rec.id)))
                .role(Role::Button)
                .accessibility_label(sound_open_a11y)
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .gap(px(12.))
                .overflow_hidden()
                .when(!can_drag, |btn| btn.cursor_pointer())
                .on_click(move |_, window, cx| {
                    let _ = weak_row.update(cx, |view, cx| {
                        if view.drag_sound_id.is_none() {
                            view.open_sound_detail(&item_for_row, window, cx);
                        }
                    });
                })
                .when_some(sound_thumb, |row, thumb| row.child(thumb))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .justify_center()
                        .gap(px(3.))
                        .overflow_hidden()
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .min_w_0()
                                .when(has_conflict, |r| {
                                    r.child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "sound-conflict-dot-{}",
                                                rec.id
                                            )))
                                            .size(px(7.))
                                            .rounded_full()
                                            .bg(warn_dot)
                                            .flex_shrink_0()
                                            .test_support(),
                                    )
                                })
                                .child(
                                    div().flex_1().min_w_0().child(
                                        Text::title_small(rec.display_name.clone())
                                            .color(title_role)
                                            .truncate_to_container(),
                                    ),
                                ),
                        )
                        .child(meta_row),
                );

        let row_content = div()
            .id(SharedString::from(format!("sound-row-body-{}", rec.id)))
            .group(row_group)
            .w_full()
            .h(px(SOUND_ROW_INNER_HEIGHT_PX))
            .flex()
            .items_center()
            .gap(px(12.))
            .min_w_0()
            .overflow_hidden()
            .test_support()
            .child(row_open_btn)
            .child(controls);

        let card = Card::elevated(SharedString::from(format!("sound-row-{}", rec.id)))
            .shape(CornerRole::Medium.shape())
            .content_padding(LogicalEdges::new(0., 16., 0., 16.))
            .gap(px(0.))
            .colors(CardColors {
                container: Some(card_bg),
                ..CardColors::default()
            })
            .child(row_content);

        let mut wrapper = div()
            .id(SharedString::from(format!("sound-drop-{}", rec.id)))
            .w_full()
            .h(px(SOUND_ROW_HEIGHT_PX));

        if can_drag {
            let drag_payload = DraggedSound {
                mod_id: rec.id.clone(),
                name: rec.display_name.clone(),
                meta_line,
            };
            let weak_view = cx.entity().downgrade();
            let row_bounds_ref = Rc::clone(&self.enabled_row_bounds);
            let initial_enabled_ids = enabled_ids_snapshot.to_vec();

            wrapper = wrapper.cursor_grab().on_drag(
                drag_payload,
                move |dragged, _offset, _window, cx| {
                    let captured_width = row_bounds_ref
                        .borrow()
                        .first()
                        .map(|b| b.size.width)
                        .filter(|w| *w > px(120.));
                    let preview_width =
                        captured_width.unwrap_or(px(SOUND_DRAG_PREVIEW_FALLBACK_WIDTH_PX));
                    let _ = weak_view.update(cx, |view, cx| {
                        view.begin_sound_drag(
                            dragged.mod_id.clone(),
                            dragged.name.clone(),
                            initial_enabled_ids.clone(),
                            captured_width,
                            cx,
                        );
                    });
                    let name = dragged.name.clone();
                    let meta_line = dragged.meta_line.clone();
                    cx.new(|_| SoundDragPreview {
                        name,
                        meta_line,
                        width: preview_width,
                    })
                },
            );
        }

        let row_body: AnyElement = if item.enabled
            && !cx.reduce_motion()
            && let Some(&(start_dy, generation)) = self.sound_slide_anims.get(&rec.id)
            && start_dy.abs() > 0.5
        {
            let anim_id = ElementId::Name(format!("sound-slide-{}-{generation}", rec.id).into());
            div()
                .relative()
                .w_full()
                .h(px(SOUND_ROW_HEIGHT_PX))
                .child(card)
                .with_animation(
                    anim_id,
                    Animation::new(SOUND_SLIDE_DURATION).with_easing(gpui::ease_out_quint()),
                    move |el, delta| el.top(px(start_dy * (1.0 - delta))),
                )
                .into_any_element()
        } else {
            card.into_any_element()
        };

        wrapper.child(row_body).into_any_element()
    }

    /// Sights Card: WT Live-style `4:5` portrait poster card with title + favorite star, full-bleed
    /// `350px` vertical preview frame, localized vehicles/scope info line (fallback single `.blk`),
    /// and size + reveal/delete/switch footer. Clicking anywhere on the card opens Sight Detail `SideSheet`.
    #[allow(clippy::too_many_arguments)]
    fn render_sight_card(
        &self,
        item: &SightViewItem,
        snap_revision: u64,
        vehicle_names: &BTreeMap<String, String>,
        has_conflict: bool,
        state: CardInteractionState,
        preview_height_px: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rec = &item.record;
        let effective_enabled =
            self.effective_mod_enabled(ModKind::Sight, &rec.id, item.enabled, snap_revision);
        let (subtitle, subtitle_monospace) = format_sight_card_info(rec, vehicle_names);

        let badges = vec![
            tonal_pill_with_id(
                SharedString::from(format!("sight-size-{}", rec.id)),
                &format_bytes(rec.byte_size),
                ColorRole::SurfaceContainerHigh,
                ColorRole::OnSurfaceVariant,
                true,
                window,
                cx,
            )
            .into_any_element(),
        ];

        let group_name = SharedString::from(format!("sight-card-{}-grp", rec.id));
        let controls = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .flex_shrink_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .opacity(0.62)
                    .group_hover(group_name, |s| s.opacity(1.0))
                    .child(self.render_secondary_card_actions(
                        ModKind::Sight,
                        &rec.id,
                        &rec.display_name,
                        state,
                    )),
            )
            .child(self.render_mod_switch(
                ModKind::Sight,
                &rec.id,
                &rec.display_name,
                effective_enabled,
                state,
                cx,
            ));

        let weak_card = cx.entity().downgrade();
        let rec_for_card = rec.clone();
        let on_card: ManageActionFn = Rc::new(move |window, cx| {
            let _ = weak_card.update(cx, |view, cx| {
                view.open_sight_detail(rec_for_card.clone(), window, cx);
            });
        });

        self.render_grid_card(
            SharedString::from(format!("sight-card-{}", rec.id)),
            ModKind::Sight,
            &rec.id,
            rec.display_name.clone(),
            subtitle,
            subtitle_monospace,
            item.preview_path
                .clone()
                .or_else(|| item.thumb_path.clone()),
            item.preview_dimensions,
            Symbol::CENTER_FOCUS_STRONG,
            rec.favorite,
            true,
            has_conflict,
            badges,
            controls,
            Some(on_card),
            effective_enabled,
            preview_height_px,
            window,
            cx,
        )
    }

    /// Hangars Card: WT Live-style `4:5` portrait poster card with title + favorite star, full-bleed
    /// `350px` vertical preview frame, entry `.blk` filename, and size + reveal/delete/radio footer.
    /// Clicking anywhere on the card opens the Hangar Detail `SideSheet`.
    fn render_hangar_card(
        &self,
        item: &HangarViewItem,
        snap_revision: u64,
        state: CardInteractionState,
        preview_height_px: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rec = &item.record;
        let effective_enabled =
            self.effective_mod_enabled(ModKind::Hangar, &rec.id, item.enabled, snap_revision);

        let badges = vec![
            tonal_pill_with_id(
                SharedString::from(format!("hangar-size-{}", rec.id)),
                &format_bytes(rec.byte_size),
                ColorRole::SurfaceContainerHigh,
                ColorRole::OnSurfaceVariant,
                true,
                window,
                cx,
            )
            .into_any_element(),
        ];

        let group_name = SharedString::from(format!("hangar-card-{}-grp", rec.id));
        let controls = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .flex_shrink_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .opacity(0.62)
                    .group_hover(group_name, |s| s.opacity(1.0))
                    .child(self.render_secondary_card_actions(
                        ModKind::Hangar,
                        &rec.id,
                        &rec.display_name,
                        state,
                    )),
            )
            .child(self.render_hangar_radio_toggle(
                &rec.id,
                &rec.display_name,
                effective_enabled,
                state,
                window,
                cx,
            ));

        let weak_card = cx.entity().downgrade();
        let rec_for_card = rec.clone();
        let on_card: ManageActionFn = Rc::new(move |window, cx| {
            let _ = weak_card.update(cx, |view, cx| {
                view.open_hangar_detail(rec_for_card.clone(), window, cx);
            });
        });

        self.render_grid_card(
            SharedString::from(format!("hangar-card-{}", rec.id)),
            ModKind::Hangar,
            &rec.id,
            rec.display_name.clone(),
            Some(rec.entry_blk.clone()),
            true,
            item.preview_path
                .clone()
                .or_else(|| item.thumb_path.clone()),
            item.preview_dimensions,
            Symbol::WAREHOUSE,
            rec.favorite,
            false,
            false,
            badges,
            controls,
            Some(on_card),
            effective_enabled,
            preview_height_px,
            window,
            cx,
        )
    }

    /// Missions Card: WT Live-style `4:5` portrait poster card with title + favorite star, full-bleed
    /// `350px` vertical preview frame, primary `.blk` filename, and size + reveal/delete/switch
    /// footer. Clicking anywhere on the card opens the Mission Detail `SideSheet`.
    fn render_mission_card(
        &self,
        item: &MissionViewItem,
        snap_revision: u64,
        state: CardInteractionState,
        preview_height_px: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rec = &item.record;
        let effective_enabled =
            self.effective_mod_enabled(ModKind::Mission, &rec.id, item.enabled, snap_revision);
        let blk_subtitle = rec.mission_blks.first().cloned();

        let badges = vec![
            tonal_pill_with_id(
                SharedString::from(format!("mission-size-{}", rec.id)),
                &format_bytes(rec.byte_size),
                ColorRole::SurfaceContainerHigh,
                ColorRole::OnSurfaceVariant,
                true,
                window,
                cx,
            )
            .into_any_element(),
        ];

        let group_name = SharedString::from(format!("mission-card-{}-grp", rec.id));
        let controls = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .flex_shrink_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .opacity(0.62)
                    .group_hover(group_name, |s| s.opacity(1.0))
                    .child(self.render_secondary_card_actions(
                        ModKind::Mission,
                        &rec.id,
                        &rec.display_name,
                        state,
                    )),
            )
            .child(self.render_mod_switch(
                ModKind::Mission,
                &rec.id,
                &rec.display_name,
                effective_enabled,
                state,
                cx,
            ));

        let weak_card = cx.entity().downgrade();
        let rec_for_card = rec.clone();
        let on_card: ManageActionFn = Rc::new(move |window, cx| {
            let _ = weak_card.update(cx, |view, cx| {
                view.open_mission_detail(rec_for_card.clone(), window, cx);
            });
        });

        self.render_grid_card(
            SharedString::from(format!("mission-card-{}", rec.id)),
            ModKind::Mission,
            &rec.id,
            rec.display_name.clone(),
            blk_subtitle,
            true,
            item.preview_path
                .clone()
                .or_else(|| item.thumb_path.clone()),
            item.preview_dimensions,
            Symbol::FLAG,
            rec.favorite,
            true,
            false,
            badges,
            controls,
            Some(on_card),
            effective_enabled,
            preview_height_px,
            window,
            cx,
        )
    }

    fn render_secondary_card_actions(
        &self,
        kind: ModKind,
        mod_id: &str,
        display_name: &str,
        state: CardInteractionState,
    ) -> impl IntoElement {
        let on_reveal = Rc::clone(&self.callbacks.on_reveal_mod);
        let on_delete = Rc::clone(&self.callbacks.on_delete_mod);

        let id_reveal = mod_id.to_owned();
        let id_delete = mod_id.to_owned();
        let name_delete = display_name.to_owned();

        let reveal_tip = rust_i18n::t!("manage.reveal_action").into_owned();
        let delete_tip = rust_i18n::t!("manage.delete_mod_action").into_owned();

        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .flex_shrink_0()
            .child(Tooltip::plain(
                SharedString::from(format!("tip-reveal-{mod_id}")),
                IconButton::standard(
                    SharedString::from(format!("mod-reveal-{mod_id}")),
                    reveal_tip.clone(),
                    symbol_icon(Symbol::FOLDER_OPEN),
                )
                .size(ControlSize::ExtraSmall)
                .on_activate(move |window, cx| {
                    on_reveal(kind, id_reveal.clone(), window, cx);
                }),
                reveal_tip,
            ))
            .child(Tooltip::plain(
                SharedString::from(format!("tip-del-{mod_id}")),
                IconButton::standard(
                    SharedString::from(format!("mod-del-{mod_id}")),
                    delete_tip.clone(),
                    symbol_icon(Symbol::DELETE),
                )
                .size(ControlSize::ExtraSmall)
                .disabled(state.delete_disabled)
                .on_activate(move |window, cx| {
                    on_delete(kind, id_delete.clone(), name_delete.clone(), window, cx);
                }),
                delete_tip,
            ))
    }

    fn render_mod_switch(
        &self,
        kind: ModKind,
        mod_id: &str,
        display_name: &str,
        enabled: bool,
        state: CardInteractionState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let weak = cx.entity().downgrade();
        let id_toggle = mod_id.to_owned();
        let name_toggle = display_name.to_owned();

        Switch::new(
            SharedString::from(format!("mod-switch-{mod_id}")),
            display_name.to_owned(),
            enabled,
        )
        .show_label(false)
        .disabled(state.is_read_only)
        .on_change(move |checked, window, cx| {
            if !state.is_read_only {
                let _ = weak.update(cx, |view, cx| {
                    view.trigger_mod_toggle(
                        kind,
                        id_toggle.clone(),
                        name_toggle.clone(),
                        checked,
                        window,
                        cx,
                    );
                });
            }
        })
    }

    /// Circular single-active radio indicator for mutually exclusive Hangar cards.
    fn render_hangar_radio_toggle(
        &self,
        mod_id: &str,
        display_name: &str,
        enabled: bool,
        state: CardInteractionState,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let weak = cx.entity().downgrade();
        let id_toggle = mod_id.to_owned();
        let name_toggle = display_name.to_owned();
        let primary = role_color(ColorRole::Primary, window, cx);
        let outline = role_color(ColorRole::Outline, window, cx);
        let ring_color = if enabled { primary } else { outline };

        gpui_base::Button::new(SharedString::from(format!("mod-switch-{mod_id}")))
            .role(Role::Button)
            .accessibility_label(display_name.to_owned())
            .aria_selected(enabled)
            .disabled(state.is_read_only)
            .size(px(32.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .when(!state.is_read_only, |btn| btn.cursor_pointer())
            .when(state.is_read_only, |btn| btn.opacity(0.38))
            .on_click(move |_, window, cx| {
                if !state.is_read_only {
                    let _ = weak.update(cx, |view, cx| {
                        view.trigger_mod_toggle(
                            ModKind::Hangar,
                            id_toggle.clone(),
                            name_toggle.clone(),
                            !enabled,
                            window,
                            cx,
                        );
                    });
                }
            })
            .child(
                div()
                    .size(px(20.))
                    .rounded_full()
                    .border_2()
                    .border_color(ring_color)
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(enabled, |ring| {
                        ring.child(div().size(px(10.)).rounded_full().bg(primary))
                    }),
            )
    }

    fn render_batch_action_bar(
        &self,
        visible_ids: &[String],
        is_read_only: bool,
        any_selected_delete_locked: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected_count = self.selected_ids.len();
        let has_selected = selected_count > 0;
        let all_visible_selected =
            !visible_ids.is_empty() && visible_ids.iter().all(|id| self.selected_ids.contains(id));

        let weak_all = cx.entity().downgrade();
        let visible_for_all = visible_ids.to_vec();
        let weak_enable = cx.entity().downgrade();
        let weak_disable = cx.entity().downgrade();
        let weak_tag_toggle = cx.entity().downgrade();
        let weak_tag_apply = cx.entity().downgrade();
        let weak_delete = cx.entity().downgrade();
        let weak_done = cx.entity().downgrade();

        let draft_tag = self.batch_tag_input.read(cx).value().trim().to_owned();

        let bar = div()
            .id("manage-batch-action-bar")
            .px(px(16.))
            .py(px(10.))
            .rounded(px(16.))
            .bg(role_color(ColorRole::SurfaceContainerHigh, window, cx))
            .border_1()
            .border_color(role_color(ColorRole::OutlineVariant, window, cx))
            .shadow_lg()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(8.))
            .child(
                Text::label_large(
                    rust_i18n::t!("detail_ux.batch_selected_count", count = selected_count)
                        .into_owned(),
                )
                .color(ColorRole::OnSurface),
            )
            .child(
                Button::text(
                    "batch-select-all-toggle",
                    if all_visible_selected {
                        rust_i18n::t!("detail_ux.batch_deselect_all").into_owned()
                    } else {
                        rust_i18n::t!("detail_ux.batch_select_all").into_owned()
                    },
                )
                .size(ControlSize::ExtraSmall)
                .disabled(visible_ids.is_empty() || self.batch_busy)
                .on_activate(move |_, cx| {
                    let _ = weak_all.update(cx, |view, cx| {
                        if all_visible_selected {
                            view.selected_ids.clear();
                        } else {
                            for id in &visible_for_all {
                                view.selected_ids.insert(id.clone());
                            }
                        }
                        cx.notify();
                    });
                }),
            )
            .child(
                Button::tonal(
                    "batch-enable-btn",
                    rust_i18n::t!("detail_ux.batch_enable").into_owned(),
                )
                .size(ControlSize::ExtraSmall)
                .disabled(is_read_only || !has_selected || self.batch_busy)
                .on_activate(move |window, cx| {
                    let _ = weak_enable.update(cx, |view, cx| {
                        view.run_batch_set_enabled(true, window, cx);
                    });
                }),
            )
            .child(
                Button::tonal(
                    "batch-disable-btn",
                    rust_i18n::t!("detail_ux.batch_disable").into_owned(),
                )
                .size(ControlSize::ExtraSmall)
                .disabled(is_read_only || !has_selected || self.batch_busy)
                .on_activate(move |window, cx| {
                    let _ = weak_disable.update(cx, |view, cx| {
                        view.run_batch_set_enabled(false, window, cx);
                    });
                }),
            )
            .when(!self.batch_tag_open, |row| {
                row.child(
                    Button::tonal(
                        "batch-add-tag-open",
                        rust_i18n::t!("detail_ux.batch_add_tag").into_owned(),
                    )
                    .size(ControlSize::ExtraSmall)
                    .leading_icon(symbol_icon(Symbol::LABEL))
                    .disabled(!has_selected || self.batch_busy)
                    .on_activate(move |_, cx| {
                        let _ = weak_tag_toggle.update(cx, |view, cx| {
                            view.batch_tag_open = true;
                            cx.notify();
                        });
                    }),
                )
            })
            .when(self.batch_tag_open, |row| {
                row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div().w(px(150.)).child(
                                TextField::outlined(
                                    "batch-tag-input",
                                    rust_i18n::t!("detail_ux.tags_title").into_owned(),
                                    &self.batch_tag_input,
                                )
                                .show_label(false)
                                .placeholder(
                                    rust_i18n::t!("detail_ux.tag_placeholder").into_owned(),
                                )
                                .min_height(px(32.))
                                .clearable(false),
                            ),
                        )
                        .child(
                            Button::filled(
                                "batch-tag-apply",
                                rust_i18n::t!("detail_ux.tag_add_btn").into_owned(),
                            )
                            .size(ControlSize::ExtraSmall)
                            .disabled(!has_selected || draft_tag.is_empty() || self.batch_busy)
                            .on_activate(move |window, cx| {
                                let _ = weak_tag_apply.update(cx, |view, cx| {
                                    view.run_batch_add_tag(window, cx);
                                });
                            }),
                        ),
                )
            })
            .child(
                Button::text(
                    "batch-delete-btn",
                    rust_i18n::t!("detail_ux.batch_delete").into_owned(),
                )
                .size(ControlSize::ExtraSmall)
                .leading_icon(symbol_icon(Symbol::DELETE))
                .disabled(!has_selected || self.batch_busy || any_selected_delete_locked)
                .on_activate(move |window, cx| {
                    let _ = weak_delete.update(cx, |view, cx| {
                        view.batch_delete_dialog
                            .update(cx, |d, cx| d.open(window, cx));
                        cx.notify();
                    });
                }),
            )
            .child(
                IconButton::standard(
                    "batch-close-btn",
                    rust_i18n::t!("detail_ux.select_done").into_owned(),
                    symbol_icon(Symbol::CLOSE),
                )
                .size(ControlSize::ExtraSmall)
                .on_activate(move |_, cx| {
                    let _ = weak_done.update(cx, |view, cx| {
                        view.multi_select_mode = false;
                        view.selected_ids.clear();
                        view.batch_tag_open = false;
                        cx.notify();
                    });
                }),
            );

        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(18.))
            .flex()
            .justify_center()
            .px(px(24.))
            .child(bar)
            .into_any_element()
    }

    fn render_empty_view(&self, total_in_cat: usize, can_adopt: bool) -> AnyElement {
        let empty_title = if total_in_cat == 0 {
            rust_i18n::t!("manage.empty_library").into_owned()
        } else {
            rust_i18n::t!("manage.empty_filtered").into_owned()
        };
        let on_import = Rc::clone(&self.callbacks.on_import_files);
        let mut empty_view =
            EmptyView::new("manage-empty", empty_title).icon(symbol_icon(Symbol::INVENTORY_2));
        if total_in_cat == 0 {
            empty_view = empty_view.primary_action(
                Button::filled(
                    "manage-empty-import-btn",
                    rust_i18n::t!("manage.import_action").into_owned(),
                )
                .size(ControlSize::Small)
                .leading_icon(symbol_icon(Symbol::UPLOAD))
                .on_activate(move |window, cx| on_import(window, cx)),
            );
            if can_adopt {
                let (label, filter_kind) = match self.category {
                    ManageCategory::Skins => (
                        rust_i18n::t!("manage.adopt_skins").into_owned(),
                        ModKind::Skin,
                    ),
                    ManageCategory::Sights => (
                        rust_i18n::t!("manage.adopt_sights").into_owned(),
                        ModKind::Sight,
                    ),
                    ManageCategory::Sounds => (
                        rust_i18n::t!("manage.adopt_sounds").into_owned(),
                        ModKind::Sound,
                    ),
                    ManageCategory::Hangars => (
                        rust_i18n::t!("manage.adopt_hangars").into_owned(),
                        ModKind::Hangar,
                    ),
                    ManageCategory::Missions => (
                        rust_i18n::t!("manage.adopt_missions").into_owned(),
                        ModKind::Mission,
                    ),
                    ManageCategory::Localization => (
                        rust_i18n::t!("manage.adopt_localization").into_owned(),
                        ModKind::Localization,
                    ),
                };
                let on_adopt = Rc::clone(&self.callbacks.on_adopt_local);
                empty_view = empty_view.secondary_action(
                    Button::tonal("manage-empty-adopt-btn", label)
                        .size(ControlSize::Small)
                        .leading_icon(symbol_icon(Symbol::FOLDER_OPEN))
                        .on_activate(move |window, cx| on_adopt(Some(filter_kind), window, cx)),
                );
            }
        }
        empty_view.into_any_element()
    }

    fn render_batch_delete_dialog(&self, cx: &mut Context<Self>) -> Dialog {
        let count = self.selected_ids.len();
        let weak = cx.entity().downgrade();

        Dialog::new(
            "manage-batch-delete-dialog",
            &self.batch_delete_dialog,
            rust_i18n::t!("detail_ux.batch_delete_title").into_owned(),
        )
        .width(px(440.))
        .icon(symbol_icon(Symbol::DELETE).size(px(24.)))
        .description(rust_i18n::t!("detail_ux.batch_delete_desc", count = count).into_owned())
        .confirm_tone(SemanticTone::Danger)
        .on_confirm(
            rust_i18n::t!("detail_ux.batch_delete_confirm", count = count).into_owned(),
            move |window, cx| {
                let _ = weak.update(cx, |view, cx| view.confirm_batch_delete(window, cx));
            },
        )
    }
}

fn extract_hangar_tweak_values(blk_text: &str) -> (String, String, String, String) {
    let Ok(doc) = wingman_blk::parse_blk(blk_text) else {
        return (String::new(), String::new(), String::new(), String::new());
    };
    let fmt_f = |v: f64| -> String {
        if v.fract() == 0.0 {
            format!("{v:.1}")
        } else {
            format!("{v}")
        }
    };
    let near = doc
        .get_property_ci("dof_near_amount")
        .and_then(|p| p.value.as_f64())
        .map(fmt_f)
        .unwrap_or_default();
    let far = doc
        .get_property_ci("dof_far_amount")
        .and_then(|p| p.value.as_f64())
        .map(fmt_f)
        .unwrap_or_default();
    let env = doc
        .get_property_ci("env")
        .and_then(|p| p.value.as_str())
        .unwrap_or_default()
        .to_owned();
    let weather = doc
        .get_property_ci("weather")
        .and_then(|p| p.value.as_str())
        .unwrap_or_default()
        .to_owned();
    (near, far, env, weather)
}

impl Render for ManageView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.close_sheets_pending {
            self.close_sheets_pending = false;
            self.close_all_detail_sheets(window, cx);
        }

        let (snap, manage_playset_id, is_locked, active_snap) = {
            let s = self.store.read(cx);
            let m_snap = s.manage_snapshot().clone();
            let active_snap = if m_snap.overview.game_running {
                Some(s.snapshot().clone())
            } else {
                None
            };
            (
                Rc::new(m_snap),
                s.manage_playset_id().map(str::to_owned),
                s.is_manage_playset_locked(),
                active_snap,
            )
        };
        let ov = &snap.overview;
        let is_viewing_vanilla = manage_playset_id.is_none();
        let is_read_only = is_viewing_vanilla || is_locked;
        let has_game_dir = ov.game_dir.is_some();
        let has_user_sights =
            !ov.discovered_user_sights.is_empty() || ov.active_user_sights_dir.is_some();
        let can_adopt =
            has_game_dir || (self.category == ManageCategory::Sights && has_user_sights);
        let game_running = ov.game_running;
        let filter = self.filter;
        let favorites_only = self.favorites_only;
        let search_query = self.search_input.read(cx).value().trim().to_lowercase();

        // Clear optimistic toggle overrides whenever the viewed playset changes or a newer
        // snapshot revision lands from background reconciliation.
        if self.last_manage_playset_id != manage_playset_id {
            self.pending_toggles.clear();
            self.last_manage_playset_id = manage_playset_id.clone();
            self.reset_grid_scroll();
        } else if !self.pending_toggles.is_empty() {
            let rev = snap.revision;
            self.pending_toggles
                .retain(|_, &mut (_, entry_rev)| entry_rev == rev);
        }

        // Clear optimistic post-drop order once a newer snapshot or different playset arrives.
        if let Some((rev, ref ps_id, _)) = self.pending_reorder
            && (snap.revision != rev || *ps_id != manage_playset_id)
        {
            self.pending_reorder = None;
        }

        // Guard against stuck placeholder state if an active drag ended outside the drop container
        // or the view switched away / became read-only while dragging.
        if self.drag_sound_id.is_some() {
            if self.category != ManageCategory::Sounds || is_read_only {
                self.clear_sound_drag();
            } else if !cx.has_active_drag() {
                self.finish_sound_drag(snap.revision, manage_playset_id.clone(), true, window, cx);
            }
        }

        let weak_menu = cx.entity().downgrade();
        let playset_menu = render_playset_menu(
            "manage-playset-menu",
            ov,
            self.playset_menu_open,
            move |next, _, cx| {
                let _ = weak_menu.update(cx, |view, cx| {
                    view.playset_menu_open = next;
                    cx.notify();
                });
            },
            self.playset_actions.clone(),
            PlaysetMenuOptions {
                selected_playset_id: manage_playset_id.as_deref(),
                on_hero_surface: false,
                disabled: false,
                lock_active_playset: game_running,
            },
            window,
            cx,
        );

        // Shared top bar across all 6 Manage tabs so switching to/from Localization never shifts it.
        let top_bar = div()
            .w_full()
            .bg(role_color(ColorRole::Surface, window, cx))
            .child(
                div()
                    .w_full()
                    .max_w(px(1120.))
                    .mx_auto()
                    .px(px(28.))
                    .pt(px(16.))
                    .pb(px(4.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(16.))
                    .child(self.render_category_switcher(window, cx))
                    .child(div().flex_shrink_0().child(playset_menu)),
            );

        if self.category == ManageCategory::Localization {
            return div()
                .id("manage-view-root")
                .size_full()
                .flex()
                .flex_col()
                .min_h_0()
                .child(top_bar)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .child(self.localization.clone()),
                );
        }

        let enabled_in_cat = match self.category {
            ManageCategory::Skins => snap.skins.enabled_count,
            ManageCategory::Sounds => snap.sounds.enabled_count,
            ManageCategory::Sights => snap.sights.enabled_count,
            ManageCategory::Localization => 0,
            ManageCategory::Hangars => snap.hangars.enabled_count,
            ManageCategory::Missions => snap.missions.enabled_count,
        };

        let mut any_selected_delete_locked = false;

        let main_workspace: AnyElement = if self.category == ManageCategory::Sounds {
            let available_tags =
                collect_unique_tags(snap.sounds.items.iter().flat_map(|i| i.record.tags.iter()));
            if let Some(ref want) = self.tag_filter
                && !available_tags.iter().any(|t| t.eq_ignore_ascii_case(want))
            {
                self.tag_filter = None;
            }
            let active_tag = self.tag_filter.as_deref();
            let available_locales: Vec<String> = {
                let mut set = BTreeSet::new();
                for item in &snap.sounds.items {
                    for loc in &item.locales {
                        let trimmed = loc.trim();
                        if !trimmed.is_empty() {
                            set.insert(trimmed.to_ascii_uppercase());
                        }
                    }
                }
                set.into_iter().collect()
            };
            let show_locale_chips = available_locales.len() >= 2;
            if !show_locale_chips
                || self.sound_locale_filter.as_ref().is_some_and(|want| {
                    !available_locales
                        .iter()
                        .any(|loc| loc.eq_ignore_ascii_case(want))
                })
            {
                self.sound_locale_filter = None;
            }
            let active_locale = self.sound_locale_filter.as_deref();
            let has_search = !search_query.is_empty();
            let matches_str = |s: &str| s.to_lowercase().contains(&search_query);
            let matches_tag = |tags: &[String]| -> bool {
                match active_tag {
                    Some(want) => tags.iter().any(|t| t.eq_ignore_ascii_case(want)),
                    None => true,
                }
            };
            let matches_locale = |locales: &[String]| -> bool {
                match active_locale {
                    Some(want) => locales.iter().any(|l| l.eq_ignore_ascii_case(want)),
                    None => true,
                }
            };
            let matches_search_tags =
                |tags: &[String]| -> bool { tags.iter().any(|t| matches_str(t)) };

            let active_ids: BTreeSet<&str> = if game_running && !is_locked {
                active_snap
                    .as_ref()
                    .map(|asnap| {
                        asnap
                            .sounds
                            .items
                            .iter()
                            .filter(|i| i.enabled)
                            .map(|i| i.record.id.as_str())
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                BTreeSet::new()
            };

            let sound_matches = |item: &&SoundViewItem| -> bool {
                (!favorites_only || item.record.favorite)
                    && matches_tag(&item.record.tags)
                    && matches_locale(&item.locales)
                    && (!has_search
                        || matches_str(&item.record.display_name)
                        || item.record.bank_files.iter().any(|b| matches_str(b))
                        || matches_search_tags(&item.record.tags))
            };
            let enabled_items: Vec<&SoundViewItem> = snap
                .sounds
                .items
                .iter()
                .filter(|item| item.enabled && filter.matches(true) && sound_matches(item))
                .collect();
            let disabled_items: Vec<&SoundViewItem> = snap
                .sounds
                .items
                .iter()
                .filter(|item| !item.enabled && filter.matches(false) && sound_matches(item))
                .collect();

            let canonical_enabled_ids: Vec<String> = enabled_items
                .iter()
                .map(|item| item.record.id.clone())
                .collect();

            if let Some(ref preview) = self.drag_preview_order
                && !same_id_set(preview, &canonical_enabled_ids)
            {
                self.clear_sound_drag();
            }

            let display_enabled_ids: Vec<String> =
                if let Some(ref preview) = self.drag_preview_order {
                    preview.clone()
                } else if let Some((_, _, ref pending)) = self.pending_reorder
                    && same_id_set(pending, &canonical_enabled_ids)
                {
                    pending.clone()
                } else {
                    canonical_enabled_ids.clone()
                };

            let mut visible_ids =
                Vec::with_capacity(display_enabled_ids.len() + disabled_items.len());
            visible_ids.extend(display_enabled_ids.iter().cloned());
            visible_ids.extend(disabled_items.iter().map(|i| i.record.id.clone()));
            self.last_visible_ids = visible_ids;

            let enabled_by_id: HashMap<&str, &SoundViewItem> = enabled_items
                .iter()
                .map(|item| (item.record.id.as_str(), *item))
                .collect();

            let mut enabled_rows = Vec::with_capacity(display_enabled_ids.len());
            let total_enabled = display_enabled_ids.len();
            for (idx, id) in display_enabled_ids.iter().enumerate() {
                if let Some(item) = enabled_by_id.get(id.as_str()) {
                    let state = CardInteractionState {
                        is_read_only,
                        delete_disabled: is_read_only
                            || (game_running && active_ids.contains(item.record.id.as_str())),
                    };
                    enabled_rows.push(self.render_sound_row(
                        item,
                        snap.revision,
                        state,
                        &canonical_enabled_ids,
                        Some((idx, total_enabled)),
                        window,
                        cx,
                    ));
                }
            }

            let mut disabled_rows = Vec::with_capacity(disabled_items.len());
            for item in disabled_items {
                let state = CardInteractionState {
                    is_read_only,
                    delete_disabled: is_read_only
                        || (game_running && active_ids.contains(item.record.id.as_str())),
                };
                disabled_rows.push(self.render_sound_row(
                    item,
                    snap.revision,
                    state,
                    &canonical_enabled_ids,
                    None,
                    window,
                    cx,
                ));
            }

            if enabled_rows.is_empty() {
                self.enabled_row_bounds.borrow_mut().clear();
            }

            let total_in_cat = snap.sounds.total_count;
            let is_empty = enabled_rows.is_empty() && disabled_rows.is_empty();
            let content_area: AnyElement = if is_empty {
                div()
                    .w_full()
                    .py(px(48.))
                    .child(self.render_empty_view(total_in_cat, can_adopt))
                    .into_any_element()
            } else {
                let has_enabled = !enabled_rows.is_empty();
                let has_disabled = !disabled_rows.is_empty();
                let has_both = has_enabled && has_disabled;

                let row_bounds_for_prepaint = Rc::clone(&self.enabled_row_bounds);
                let row_bounds_for_move = Rc::clone(&self.enabled_row_bounds);
                let weak_move = cx.entity().downgrade();
                let weak_drop = cx.entity().downgrade();
                let snap_rev = snap.revision;
                let drop_playset_id = manage_playset_id.clone();

                div()
                    .id("manage-sounds-list")
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(SOUND_ROW_GAP_PX))
                    .when(has_enabled, |col| {
                        let enabled_list = div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(SOUND_ROW_GAP_PX))
                            .on_children_prepainted(move |bounds, _, _| {
                                *row_bounds_for_prepaint.borrow_mut() = bounds;
                            })
                            .id("sounds-enabled-list")
                            .when(!is_read_only, |list| {
                                list.can_drop(|any, _, _| any.is::<DraggedSound>())
                                    .on_drag_move::<DraggedSound>(move |event, window, cx| {
                                        cx.set_active_drag_cursor_style(
                                            CursorStyle::ClosedHand,
                                            window,
                                        );
                                        let bounds = row_bounds_for_move.borrow();
                                        let cursor_y = event.event.position.y;
                                        let dragged_id = event.drag(cx).mod_id.clone();
                                        let slot = resolve_sound_drag_slot(
                                            &bounds,
                                            cursor_y,
                                            has_disabled,
                                        );
                                        drop(bounds);
                                        let _ = weak_move.update(cx, |view, cx| {
                                            view.handle_sound_drag_move(&dragged_id, slot, cx);
                                        });
                                    })
                                    .on_drop::<DraggedSound>(move |_, window, cx| {
                                        let _ = weak_drop.update(cx, |view, cx| {
                                            view.finish_sound_drag(
                                                snap_rev,
                                                drop_playset_id.clone(),
                                                false,
                                                window,
                                                cx,
                                            );
                                        });
                                    })
                            })
                            .children(enabled_rows);
                        col.child(enabled_list)
                    })
                    .when(has_both, |col| {
                        col.child(
                            div()
                                .id("sounds-enabled-disabled-divider")
                                .w_full()
                                .py(px(4.))
                                .child(Divider::horizontal()),
                        )
                    })
                    .children(disabled_rows)
                    .into_any_element()
            };

            let show_sound_stale_banner = snap.sounds.stale_count > 0;
            let stale_sound_count = snap.sounds.stale_count;
            let sound_locales_for_strip: &[String] = if show_locale_chips {
                &available_locales
            } else {
                &[]
            };
            let secondary_filter_strip = self.render_secondary_filter_strip(
                &available_tags,
                sound_locales_for_strip,
                window,
                cx,
            );
            let scroll_body = div()
                .id("manage-cards-scroll")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .child(
                    div()
                        .w_full()
                        .max_w(px(1120.))
                        .mx_auto()
                        .px(px(28.))
                        .pt(px(14.))
                        .pb(px(28.))
                        .flex()
                        .flex_col()
                        .gap(px(14.))
                        .child(self.render_filter_bar(
                            can_adopt,
                            total_in_cat,
                            enabled_in_cat,
                            window,
                            cx,
                        ))
                        .when_some(secondary_filter_strip, |col, strip| col.child(strip))
                        .when(show_sound_stale_banner, |col| {
                            col.child(
                                Banner::new(
                                    "manage-sounds-stale-banner",
                                    rust_i18n::t!(
                                        "manage.sound_detail.stale_list_banner",
                                        count = stale_sound_count
                                    )
                                    .into_owned(),
                                )
                                .tone(SemanticTone::Warning)
                                .icon(symbol_icon(Symbol::HISTORY)),
                            )
                        })
                        .child(content_area),
                );

            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(scroll_body)
                .child(Scrollbar::vertical("manage-scrollbar", &self.scroll))
                .into_any_element()
        } else {
            let category = self.category;
            let (filtered_count, available_tags) = {
                let cache = self.ensure_grid_cache(&snap, manage_playset_id.clone(), search_query);
                (cache.filtered_indices.len(), cache.available_tags.clone())
            };
            let total_in_cat = match category {
                ManageCategory::Skins => snap.skins.total_count,
                ManageCategory::Sights => snap.sights.total_count,
                ManageCategory::Hangars => snap.hangars.total_count,
                ManageCategory::Missions => snap.missions.total_count,
                ManageCategory::Sounds | ManageCategory::Localization => 0,
            };

            let active_ids: Rc<BTreeSet<String>> = if game_running {
                let set = match (category, active_snap.as_ref()) {
                    (ManageCategory::Skins, Some(asnap)) => asnap
                        .skins
                        .items
                        .iter()
                        .filter(|i| i.enabled)
                        .map(|i| i.record.id.clone())
                        .collect(),
                    (ManageCategory::Sights, Some(asnap)) => asnap
                        .sights
                        .items
                        .iter()
                        .filter(|i| i.enabled)
                        .map(|i| i.record.id.clone())
                        .collect(),
                    (ManageCategory::Missions, Some(asnap)) => asnap
                        .missions
                        .items
                        .iter()
                        .filter(|i| i.enabled)
                        .map(|i| i.record.id.clone())
                        .collect(),
                    _ => BTreeSet::new(),
                };
                Rc::new(set)
            } else {
                Rc::new(BTreeSet::new())
            };
            let active_hangar_id: Option<String> =
                if game_running && !is_locked && category == ManageCategory::Hangars {
                    active_snap
                        .as_ref()
                        .and_then(|asnap| asnap.hangars.active_hangar_id.clone())
                } else {
                    None
                };

            if !self.selected_ids.is_empty() && supports_multi_select(category) {
                let valid_ids: BTreeSet<&str> = match category {
                    ManageCategory::Skins => snap
                        .skins
                        .items
                        .iter()
                        .map(|i| i.record.id.as_str())
                        .collect(),
                    ManageCategory::Sights => snap
                        .sights
                        .items
                        .iter()
                        .map(|i| i.record.id.as_str())
                        .collect(),
                    ManageCategory::Missions => snap
                        .missions
                        .items
                        .iter()
                        .map(|i| i.record.id.as_str())
                        .collect(),
                    _ => BTreeSet::new(),
                };
                self.selected_ids
                    .retain(|id| valid_ids.contains(id.as_str()));
                any_selected_delete_locked = game_running
                    && self
                        .selected_ids
                        .iter()
                        .any(|id| active_ids.contains(id.as_str()));
            }

            let (grid_cols, grid_preview_height_px) = compute_grid_metrics(
                self.measured_grid_width,
                f32::from(window.viewport_size().width),
            );
            let card_inner_height_px = GRID_CARD_HEADER_HEIGHT_PX
                + grid_preview_height_px
                + GRID_CARD_INFO_HEIGHT_PX
                + GRID_CARD_FOOTER_HEIGHT_PX;
            let card_outer_height_px = card_inner_height_px + GRID_CARD_BORDER_PX;
            let row_height_px = card_outer_height_px + GRID_CARD_GAP_PX;
            let row_count = filtered_count.div_ceil(grid_cols);
            self.clamp_grid_scroll(row_count, row_height_px);

            let secondary_filter_strip =
                self.render_secondary_filter_strip(&available_tags, &[], window, cx);
            let weak_measure = cx.entity().downgrade();
            let prev_measured = self.measured_grid_width;
            let pinned_header = div().w_full().flex_shrink_0().child(
                div()
                    .w_full()
                    .max_w(px(1120.))
                    .mx_auto()
                    .px(px(28.))
                    .pt(px(14.))
                    .pb(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .on_children_prepainted(move |bounds, window, cx| {
                        if let Some(first_child) = bounds.first() {
                            let measured = f32::from(first_child.size.width);
                            if measured > 120.0 && (measured - prev_measured).abs() > 1.0 {
                                let weak = weak_measure.clone();
                                window.defer(cx, move |_, cx| {
                                    let _ = weak.update(cx, |view, cx| {
                                        if (view.measured_grid_width - measured).abs() > 1.0 {
                                            view.measured_grid_width = measured;
                                            cx.notify();
                                        }
                                    });
                                });
                            }
                        }
                    })
                    .child(self.render_filter_bar(
                        can_adopt,
                        total_in_cat,
                        enabled_in_cat,
                        window,
                        cx,
                    ))
                    .when_some(secondary_filter_strip, |col, strip| col.child(strip)),
            );

            let grid_viewport: AnyElement = if filtered_count == 0 {
                div()
                    .w_full()
                    .max_w(px(1120.))
                    .mx_auto()
                    .px(px(28.))
                    .py(px(48.))
                    .child(self.render_empty_view(total_in_cat, can_adopt))
                    .into_any_element()
            } else {
                let snap_for_list = Rc::clone(&snap);
                let active_ids_for_list = Rc::clone(&active_ids);
                let active_hangar_for_list = active_hangar_id.clone();
                let conflicted_sight_ids: Rc<BTreeSet<String>> =
                    if category == ManageCategory::Sights {
                        let mut set = BTreeSet::new();
                        for c in &snap.sights.sight_conflicts {
                            set.insert(c.winner_mod_id.clone());
                            for oid in &c.overridden_mod_ids {
                                set.insert(oid.clone());
                            }
                        }
                        Rc::new(set)
                    } else {
                        Rc::new(BTreeSet::new())
                    };
                let cols = grid_cols;
                let preview_height_px = grid_preview_height_px;

                uniform_list(
                    "manage-cards-scroll",
                    row_count,
                    cx.processor(move |view, range: std::ops::Range<usize>, window, cx| {
                        let Some(cache) = view.grid_cache.as_ref() else {
                            return Vec::new();
                        };
                        let indices = &cache.filtered_indices;
                        let mut rows = Vec::with_capacity(range.len());
                        for row_ix in range {
                            let start = row_ix * cols;
                            if start >= indices.len() {
                                break;
                            }
                            let end = (start + cols).min(indices.len());
                            let mut row = div()
                                .w_full()
                                .max_w(px(1120.))
                                .mx_auto()
                                .px(px(28.))
                                .h(px(card_outer_height_px))
                                .flex()
                                .items_stretch()
                                .gap(px(GRID_CARD_GAP_PX));

                            let mut rendered_in_row = 0usize;
                            for &item_idx in &indices[start..end] {
                                let card = match category {
                                    ManageCategory::Skins => {
                                        snap_for_list.skins.items.get(item_idx).map(|item| {
                                            let state = CardInteractionState {
                                                is_read_only,
                                                delete_disabled: is_read_only
                                                    || (game_running
                                                        && active_ids_for_list
                                                            .contains(item.record.id.as_str())),
                                            };
                                            view.render_skin_card(
                                                item,
                                                snap_for_list.revision,
                                                state,
                                                preview_height_px,
                                                window,
                                                cx,
                                            )
                                        })
                                    }
                                    ManageCategory::Sights => {
                                        snap_for_list.sights.items.get(item_idx).map(|item| {
                                            let state = CardInteractionState {
                                                is_read_only,
                                                delete_disabled: is_read_only
                                                    || (game_running
                                                        && active_ids_for_list
                                                            .contains(item.record.id.as_str())),
                                            };
                                            view.render_sight_card(
                                                item,
                                                snap_for_list.revision,
                                                &snap_for_list.overview.vehicle_names,
                                                conflicted_sight_ids
                                                    .contains(item.record.id.as_str()),
                                                state,
                                                preview_height_px,
                                                window,
                                                cx,
                                            )
                                        })
                                    }
                                    ManageCategory::Hangars => {
                                        snap_for_list.hangars.items.get(item_idx).map(|item| {
                                            let state = CardInteractionState {
                                                is_read_only,
                                                delete_disabled: is_read_only
                                                    || (game_running
                                                        && active_hangar_for_list.as_deref()
                                                            == Some(item.record.id.as_str())),
                                            };
                                            view.render_hangar_card(
                                                item,
                                                snap_for_list.revision,
                                                state,
                                                preview_height_px,
                                                window,
                                                cx,
                                            )
                                        })
                                    }
                                    ManageCategory::Missions => {
                                        snap_for_list.missions.items.get(item_idx).map(|item| {
                                            let state = CardInteractionState {
                                                is_read_only,
                                                delete_disabled: is_read_only
                                                    || (game_running
                                                        && active_ids_for_list
                                                            .contains(item.record.id.as_str())),
                                            };
                                            view.render_mission_card(
                                                item,
                                                snap_for_list.revision,
                                                state,
                                                preview_height_px,
                                                window,
                                                cx,
                                            )
                                        })
                                    }
                                    ManageCategory::Sounds | ManageCategory::Localization => None,
                                };
                                if let Some(card) = card {
                                    row = row.child(div().flex_1().min_w_0().child(card));
                                    rendered_in_row += 1;
                                }
                            }
                            for _ in rendered_in_row..cols {
                                row = row.child(div().flex_1().min_w_0());
                            }
                            rows.push(
                                div()
                                    .id(SharedString::from(format!("manage-grid-row-{row_ix}")))
                                    .w_full()
                                    .h(px(row_height_px))
                                    .pb(px(GRID_CARD_GAP_PX))
                                    .child(row),
                            );
                        }
                        rows
                    }),
                )
                .size_full()
                .track_scroll(&self.grid_scroll)
                .into_any_element()
            };

            let batch_bar =
                (self.multi_select_mode && supports_multi_select(category)).then(|| {
                    self.render_batch_action_bar(
                        self.visible_ids(),
                        is_read_only,
                        any_selected_delete_locked,
                        window,
                        cx,
                    )
                });

            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .child(pinned_header)
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .child(grid_viewport)
                        .child(Scrollbar::vertical("manage-scrollbar", &self.grid_scroll)),
                )
                .when_some(batch_bar, |container, bar| container.child(bar))
                .into_any_element()
        };

        let shared_meta_callbacks = self.make_detail_meta_callbacks(cx);

        let sight_detail_locked = game_running
            && self.sight_detail_session.as_ref().is_some_and(|sess| {
                active_snap.as_ref().is_some_and(|asnap| {
                    asnap
                        .sights
                        .items
                        .iter()
                        .any(|item| item.enabled && item.record.id == sess.sight_id)
                })
            });
        let sight_meta_state = self.sight_detail_session.as_ref().and_then(|sess| {
            self.build_detail_meta_state(
                &snap,
                ModKind::Sight,
                &sess.sight_id,
                is_read_only,
                sight_detail_locked,
            )
        });

        let weak_detail = cx.entity().downgrade();
        let detail_reveal_cb = Rc::clone(&self.callbacks.on_reveal_mod);
        let detail_sight_id = self
            .sight_detail_session
            .as_ref()
            .map(|s| s.sight_id.clone());
        let sight_detail_callbacks = SightDetailCallbacks {
            meta: shared_meta_callbacks.clone(),
            on_preview_mode_change: {
                let weak = weak_detail.clone();
                Rc::new(move |mode, _, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        if let Some(sess) = view.sight_detail_session.as_mut() {
                            sess.preview_mode = mode;
                            cx.notify();
                        }
                    });
                })
            },
            on_canvas_state_change: {
                let weak = weak_detail.clone();
                Rc::new(move |next_state, window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.update_sight_canvas_state(next_state, window, cx);
                    });
                })
            },
            on_open_reticle_lightbox: {
                let weak = weak_detail.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.open_sight_reticle_lightbox(window, cx);
                    });
                })
            },
            on_toggle_show_all_targets: {
                let weak = weak_detail.clone();
                Rc::new(move |_, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        if let Some(sess) = view.sight_detail_session.as_mut() {
                            sess.show_all_applied_targets = !sess.show_all_applied_targets;
                            cx.notify();
                        }
                    });
                })
            },
            on_rename: {
                let weak = weak_detail.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.rename_sight_detail(window, cx);
                    });
                })
            },
            on_add_target: {
                let weak = weak_detail.clone();
                Rc::new(move |target_id, window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.add_sight_target(target_id, window, cx);
                    });
                })
            },
            on_remove_target: {
                let weak = weak_detail.clone();
                Rc::new(move |target_id, window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.remove_sight_target(target_id, window, cx);
                    });
                })
            },
            on_clear_all_targets: {
                let weak = weak_detail.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.apply_sight_targets_change(Some(Vec::new()), false, window, cx);
                    });
                })
            },
            on_apply_all_targets: {
                let weak = weak_detail.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.apply_sight_targets_change(None, true, window, cx);
                    });
                })
            },
            on_patch_match_now: {
                let weak = weak_detail.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.patch_sight_detail_match(window, cx);
                    });
                })
            },
            on_reveal: Rc::new(move |window, cx| {
                if let Some(id) = detail_sight_id.clone() {
                    detail_reveal_cb(ModKind::Sight, id, window, cx);
                }
            }),
            on_close: {
                let weak = weak_detail.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.sight_detail_session = None;
                        view.sight_blk_editor = None;
                        view.detail_url_editing = false;
                        view.lightbox_preview = None;
                        view.sight_reticle_lightbox_open = false;
                        view.sight_geometry_req_gen = view.sight_geometry_req_gen.wrapping_add(1);
                        view.sight_detail_sheet
                            .update(cx, |d, cx| d.close(window, cx));
                        cx.notify();
                    });
                })
            },
            on_closed: {
                let weak = weak_detail.clone();
                Rc::new(move |_, _, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        if view
                            .sight_detail_session
                            .as_ref()
                            .is_some_and(|s| !s.saving && !s.renaming)
                        {
                            view.sight_detail_session = None;
                            view.sight_blk_editor = None;
                            view.detail_url_editing = false;
                            view.lightbox_preview = None;
                            view.sight_reticle_lightbox_open = false;
                            view.sight_geometry_req_gen =
                                view.sight_geometry_req_gen.wrapping_add(1);
                            cx.notify();
                        }
                    });
                })
            },
        };

        let sight_detail_ext = SightDetailExtensions {
            sight_conflicts: &snap.sights.sight_conflicts,
            blk_editor_state: self.sight_blk_editor.as_ref(),
            on_toggle_params_expanded: Some({
                let weak = weak_detail.clone();
                Rc::new(move |_, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        if let Some(sess) = view.sight_detail_session.as_mut() {
                            sess.params_expanded = !sess.params_expanded;
                            if sess.params_expanded && sess.param_draft.is_none() {
                                sess.sync_param_draft_from_geometry();
                            }
                            cx.notify();
                        }
                    });
                })
            }),
            on_update_param_draft: Some({
                let weak = weak_detail.clone();
                Rc::new(move |draft, _, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        if let Some(sess) = view.sight_detail_session.as_mut() {
                            sess.param_draft = Some(draft);
                            cx.notify();
                        }
                    });
                })
            }),
            on_apply_sight_params: Some({
                let weak = weak_detail.clone();
                Rc::new(move |blk_rel, patch, window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.apply_sight_detail_params(blk_rel, patch, window, cx);
                    });
                })
            }),
            on_open_blk_editor: Some({
                let weak = weak_detail.clone();
                Rc::new(move |blk_rel, window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.open_sight_blk_editor(blk_rel, window, cx);
                    });
                })
            }),
            on_save_blk_editor: Some({
                let weak = weak_detail.clone();
                Rc::new(move |blk_rel, content, window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.save_sight_blk_editor(blk_rel, content, window, cx);
                    });
                })
            }),
            on_close_blk_editor: Some({
                let weak = weak_detail.clone();
                Rc::new(move |_, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.sight_blk_editor = None;
                        if let Some(sess) = view.sight_detail_session.as_mut() {
                            sess.blk_editor_open = false;
                            sess.blk_editor_error = None;
                        }
                        cx.notify();
                    });
                })
            }),
        };

        let sight_detail_sheet = render_sight_detail_sheet_ext(
            &self.sight_detail_sheet,
            self.sight_detail_session.as_ref(),
            sight_meta_state.as_ref(),
            &ov.vehicle_names,
            sight_detail_locked,
            &self.detail_rename_input,
            &self.sight_detail_search_input,
            &self.detail_tag_input,
            &self.detail_url_input,
            &self.sight_detail_scroll,
            sight_detail_callbacks,
            sight_detail_ext,
            window,
            cx,
        );

        let skin_detail_locked = game_running
            && self.skin_detail_session.as_ref().is_some_and(|sess| {
                active_snap.as_ref().is_some_and(|asnap| {
                    asnap
                        .skins
                        .items
                        .iter()
                        .any(|item| item.enabled && item.record.id == sess.skin_id)
                })
            });
        let skin_meta_state = self.skin_detail_session.as_ref().and_then(|sess| {
            self.build_detail_meta_state(
                &snap,
                ModKind::Skin,
                &sess.skin_id,
                is_read_only,
                skin_detail_locked,
            )
        });
        let skin_reveal_cb = Rc::clone(&self.callbacks.on_reveal_mod);
        let detail_skin_id = self.skin_detail_session.as_ref().map(|s| s.skin_id.clone());
        let skin_detail_callbacks = SkinDetailCallbacks {
            meta: shared_meta_callbacks.clone(),
            on_rename: {
                let weak = weak_detail.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| view.rename_skin_detail(window, cx));
                })
            },
            on_fix_extensions: {
                let weak = weak_detail.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| view.fix_skin_detail_extensions(window, cx));
                })
            },
            on_filter_vehicle: {
                let weak = weak_detail.clone();
                Rc::new(move |vehicle_label, window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.close_all_detail_sheets(window, cx);
                        view.category = ManageCategory::Skins;
                        view.vehicle_filter = Some(vehicle_label);
                        view.scroll.set_offset(gpui::Point::default());
                        view.reset_grid_scroll();
                        cx.notify();
                    });
                })
            },
            on_reveal: Rc::new(move |window, cx| {
                if let Some(id) = detail_skin_id.clone() {
                    skin_reveal_cb(ModKind::Skin, id, window, cx);
                }
            }),
            on_close: {
                let weak = weak_detail.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.skin_detail_session = None;
                        view.skin_blk_editor = None;
                        view.detail_url_editing = false;
                        view.lightbox_preview = None;
                        view.skin_detail_sheet
                            .update(cx, |d, cx| d.close(window, cx));
                        cx.notify();
                    });
                })
            },
            on_closed: {
                let weak = weak_detail.clone();
                Rc::new(move |_, _, cx| {
                    let _ =
                        weak.update(cx, |view, cx| {
                            if view.skin_detail_session.as_ref().is_some_and(|s| {
                                !s.saving && !s.renaming && !s.deploy_folder_saving
                            }) {
                                view.skin_detail_session = None;
                                view.skin_blk_editor = None;
                                view.detail_url_editing = false;
                                view.lightbox_preview = None;
                                cx.notify();
                            }
                        });
                })
            },
        };
        let skin_detail_ext = SkinDetailExtensions {
            blk_editor_state: self.skin_blk_editor.as_ref(),
            on_clean_orphan_textures: Some({
                let weak = weak_detail.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.clean_skin_detail_orphans(window, cx);
                    });
                })
            }),
            on_open_blk_editor: Some({
                let weak = weak_detail.clone();
                Rc::new(move |blk_rel, window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.open_skin_blk_editor(blk_rel, window, cx);
                    });
                })
            }),
            on_save_blk_editor: Some({
                let weak = weak_detail.clone();
                Rc::new(move |blk_rel, content, window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.save_skin_blk_editor(blk_rel, content, window, cx);
                    });
                })
            }),
            on_close_blk_editor: Some({
                let weak = weak_detail.clone();
                Rc::new(move |_, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.skin_blk_editor = None;
                        if let Some(sess) = view.skin_detail_session.as_mut() {
                            sess.blk_editor_open = false;
                            sess.blk_editor_error = None;
                        }
                        cx.notify();
                    });
                })
            }),
            deploy_folder_input: Some(&self.skin_deploy_folder_input),
            on_start_edit_deploy_folder: Some({
                let weak = weak_detail.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.start_edit_skin_deploy_folder(window, cx);
                    });
                })
            }),
            on_save_deploy_folder: Some({
                let weak = weak_detail.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.save_skin_deploy_folder(window, cx);
                    });
                })
            }),
            on_cancel_edit_deploy_folder: Some({
                let weak = weak_detail.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.cancel_edit_skin_deploy_folder(window, cx);
                    });
                })
            }),
        };
        let skin_detail_sheet = render_skin_detail_sheet_ext(
            &self.skin_detail_sheet,
            self.skin_detail_session.as_ref(),
            skin_meta_state.as_ref(),
            skin_detail_locked,
            &self.detail_rename_input,
            &self.detail_tag_input,
            &self.detail_url_input,
            &self.skin_detail_scroll,
            skin_detail_callbacks,
            skin_detail_ext,
            window,
            cx,
        );

        let sound_detail_locked = game_running
            && self.sound_detail_session.as_ref().is_some_and(|sess| {
                active_snap.as_ref().is_some_and(|asnap| {
                    asnap
                        .sounds
                        .items
                        .iter()
                        .any(|item| item.enabled && item.record.id == sess.sound_id)
                })
            });
        let sound_meta_state = self.sound_detail_session.as_ref().and_then(|sess| {
            self.build_detail_meta_state(
                &snap,
                ModKind::Sound,
                &sess.sound_id,
                is_read_only,
                sound_detail_locked,
            )
        });
        let sound_reveal_cb = Rc::clone(&self.callbacks.on_reveal_mod);
        let detail_sound_id = self
            .sound_detail_session
            .as_ref()
            .map(|s| s.sound_id.clone());
        let sound_detail_callbacks = SoundDetailCallbacks {
            meta: shared_meta_callbacks.clone(),
            on_rename: {
                let weak = weak_detail.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| view.rename_sound_detail(window, cx));
                })
            },
            on_toggle_bank: {
                let weak = weak_detail.clone();
                Rc::new(move |bank, disabled, window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.toggle_sound_detail_bank(bank, disabled, window, cx);
                    });
                })
            },
            on_toggle_domain: {
                let weak = weak_detail.clone();
                Rc::new(move |domain, disabled, window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.toggle_sound_detail_domain(domain, disabled, window, cx);
                    });
                })
            },
            on_mark_verified: {
                let weak = weak_detail.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| view.mark_sound_detail_verified(window, cx));
                })
            },
            on_reveal: Rc::new(move |window, cx| {
                if let Some(id) = detail_sound_id.clone() {
                    sound_reveal_cb(ModKind::Sound, id, window, cx);
                }
            }),
            on_close: {
                let weak = weak_detail.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.sound_detail_session = None;
                        view.detail_url_editing = false;
                        view.lightbox_preview = None;
                        view.sound_detail_sheet
                            .update(cx, |d, cx| d.close(window, cx));
                        cx.notify();
                    });
                })
            },
            on_closed: {
                let weak = weak_detail.clone();
                Rc::new(move |_, _, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        if view
                            .sound_detail_session
                            .as_ref()
                            .is_some_and(|s| !s.saving && !s.renaming)
                        {
                            view.sound_detail_session = None;
                            view.detail_url_editing = false;
                            view.lightbox_preview = None;
                            cx.notify();
                        }
                    });
                })
            },
        };
        let sound_detail_sheet = render_sound_detail_sheet(
            &self.sound_detail_sheet,
            self.sound_detail_session.as_ref(),
            sound_meta_state.as_ref(),
            &snap.sounds,
            ov.game_version.as_deref(),
            is_read_only,
            false,
            &self.detail_rename_input,
            &self.detail_tag_input,
            &self.detail_url_input,
            &self.sound_detail_scroll,
            sound_detail_callbacks,
            window,
            cx,
        );

        let sound_effective_sheet = render_effective_banks_sheet(
            &self.sound_effective_sheet,
            &snap.sounds,
            &self.sound_effective_scroll,
            {
                let weak = weak_detail.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.sound_effective_sheet
                            .update(cx, |d, cx| d.close(window, cx));
                        cx.notify();
                    });
                })
            },
            window,
            cx,
        );

        let resource_detail_locked = game_running
            && self.resource_detail_session.as_ref().is_some_and(|sess| {
                active_snap
                    .as_ref()
                    .is_some_and(|asnap| match sess.mod_kind() {
                        ModKind::Hangar => asnap
                            .hangars
                            .items
                            .iter()
                            .any(|i| i.enabled && i.record.id == sess.mod_id),
                        ModKind::Mission => asnap
                            .missions
                            .items
                            .iter()
                            .any(|i| i.enabled && i.record.id == sess.mod_id),
                        _ => false,
                    })
            });
        let resource_meta_state = self.resource_detail_session.as_ref().and_then(|sess| {
            self.build_detail_meta_state(
                &snap,
                sess.mod_kind(),
                &sess.mod_id,
                is_read_only,
                resource_detail_locked,
            )
        });
        let resource_reveal_cb = Rc::clone(&self.callbacks.on_reveal_mod);
        let detail_resource_ref = self
            .resource_detail_session
            .as_ref()
            .map(|s| (s.mod_kind(), s.mod_id.clone()));
        let resource_detail_callbacks = ResourceDetailCallbacks {
            meta: shared_meta_callbacks,
            on_rename: {
                let weak = weak_detail.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| view.rename_resource_detail(window, cx));
                })
            },
            on_patch_hangar_params: {
                let weak = weak_detail.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.patch_hangar_params_detail(window, cx);
                    });
                })
            },
            on_toggle_blk_editor: {
                let weak = weak_detail.clone();
                let locked = resource_detail_locked;
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.toggle_hangar_blk_editor(locked, window, cx);
                    });
                })
            },
            on_save_blk: {
                let weak = weak_detail.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| view.save_hangar_blk_editor(window, cx));
                })
            },
            on_toggle_vehicle_picker: {
                let weak = weak_detail.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.toggle_mission_vehicle_picker(window, cx);
                    });
                })
            },
            on_replace_player_vehicle: {
                let weak = weak_detail.clone();
                Rc::new(move |new_unit, window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.replace_mission_player_vehicle_detail(new_unit, window, cx);
                    });
                })
            },
            on_reveal: Rc::new(move |window, cx| {
                if let Some((kind, id)) = detail_resource_ref.clone() {
                    resource_reveal_cb(kind, id, window, cx);
                }
            }),
            on_close: {
                let weak = weak_detail.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.resource_detail_session = None;
                        view.resource_blk_editor = None;
                        view.detail_url_editing = false;
                        view.lightbox_preview = None;
                        view.resource_detail_sheet
                            .update(cx, |d, cx| d.close(window, cx));
                        cx.notify();
                    });
                })
            },
            on_closed: {
                let weak = weak_detail.clone();
                Rc::new(move |_, _, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        if view
                            .resource_detail_session
                            .as_ref()
                            .is_some_and(|s| !s.saving && !s.blk_editor_saving)
                        {
                            view.resource_detail_session = None;
                            view.resource_blk_editor = None;
                            view.detail_url_editing = false;
                            view.lightbox_preview = None;
                            cx.notify();
                        }
                    });
                })
            },
        };
        let resource_detail_inputs = ResourceDetailInputs {
            rename: &self.detail_rename_input,
            tag: &self.detail_tag_input,
            url: &self.detail_url_input,
            hangar_dof_near: &self.hangar_dof_near_input,
            hangar_dof_far: &self.hangar_dof_far_input,
            hangar_env: &self.hangar_env_input,
            hangar_weather: &self.hangar_weather_input,
            blk_editor: self.resource_blk_editor.as_ref(),
            mission_vehicle_search: &self.mission_vehicle_search_input,
        };
        let resource_detail_sheet = render_resource_detail_sheet(
            &self.resource_detail_sheet,
            self.resource_detail_session.as_ref(),
            resource_meta_state.as_ref(),
            &snap.overview.vehicle_names,
            resource_detail_locked,
            resource_detail_inputs,
            &self.resource_detail_scroll,
            resource_detail_callbacks,
            window,
            cx,
        );

        let batch_delete_dialog = self.render_batch_delete_dialog(cx);

        let lightbox_overlay = self.lightbox_preview.as_ref().map(|(source, dims)| {
            let mut props = PreviewLightboxProps::new("manage-preview", source);
            props.dimensions = *dims;
            props.focus_handle = Some(&self.lightbox_focus);
            props.scroll = Some(&self.lightbox_scroll);
            props.labels = localized_preview_labels();
            let weak_lb = weak_detail.clone();
            render_preview_lightbox(
                props,
                Rc::new(move |window, cx| {
                    let _ = weak_lb.update(cx, |view, cx| view.close_lightbox(window, cx));
                }),
                window,
                cx,
            )
        });
        let sight_reticle_lightbox_overlay = if self.sight_reticle_lightbox_open {
            self.sight_detail_session.as_ref().map(|sess| {
                let mut lb_props = SightLightboxProps::new(
                    "manage-sight-reticle",
                    sess.canvas_content(),
                    sess.canvas_state,
                    &sess.blk_files,
                );
                lb_props.focus_handle = Some(&self.lightbox_focus);
                lb_props.labels = localized_sight_canvas_labels();
                let weak_state = weak_detail.clone();
                let weak_close = weak_detail.clone();
                render_sight_lightbox(
                    lb_props,
                    Some(Rc::new(move |next_state, window, cx| {
                        let _ = weak_state.update(cx, |view, cx| {
                            view.update_sight_canvas_state(next_state, window, cx);
                        });
                    })),
                    Rc::new(move |window, cx| {
                        let _ = weak_close.update(cx, |view, cx| view.close_lightbox(window, cx));
                    }),
                    window,
                    cx,
                )
            })
        } else {
            None
        };

        div()
            .id("manage-view-root")
            .track_focus(&self.focus_handle)
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .min_h_0()
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                let key = event.keystroke.key.as_str();
                let mods = &event.keystroke.modifiers;
                if key == "escape"
                    && (view.lightbox_preview.is_some() || view.sight_reticle_lightbox_open)
                {
                    cx.stop_propagation();
                    view.close_lightbox(window, cx);
                    return;
                }
                if view.is_any_text_input_focused(window, cx) {
                    return;
                }
                if mods.control
                    && !mods.alt
                    && !mods.shift
                    && !mods.platform
                    && key.eq_ignore_ascii_case("v")
                    && view.active_detail_target().is_some()
                {
                    cx.stop_propagation();
                    view.paste_active_detail_preview(window, cx);
                    return;
                }
                if !mods.control
                    && !mods.alt
                    && !mods.platform
                    && view.lightbox_preview.is_none()
                    && !view.sight_reticle_lightbox_open
                    && view.active_detail_target().is_some()
                {
                    match key {
                        "left" => {
                            cx.stop_propagation();
                            view.step_active_detail(-1, window, cx);
                        }
                        "right" => {
                            cx.stop_propagation();
                            view.step_active_detail(1, window, cx);
                        }
                        _ => {}
                    }
                }
            }))
            // Top bar: Left-aligned category switcher + Right-aligned Playset dropdown menu
            .child(top_bar)
            // Scrollable cards area (virtualized uniform_list for grids; draggable list for Sounds)
            .child(main_workspace)
            .child(sight_detail_sheet)
            .child(skin_detail_sheet)
            .child(sound_detail_sheet)
            .child(sound_effective_sheet)
            .child(resource_detail_sheet)
            .child(batch_delete_dialog)
            .when_some(lightbox_overlay, |root, lb| root.child(lb))
            .when_some(sight_reticle_lightbox_overlay, |root, lb| root.child(lb))
    }
}

fn format_sight_card_info(
    rec: &SightRecord,
    vehicle_names: &BTreeMap<String, String>,
) -> (Option<String>, bool) {
    let label_for = |target: &str| {
        if target.eq_ignore_ascii_case("all_tanks") {
            rust_i18n::t!("manage.sight_scope_all").into_owned()
        } else {
            localized_vehicle_name(vehicle_names, target)
        }
    };

    if rec.has_usersights_structure {
        let targets: Vec<String> = if let Some(selected) = &rec.selected_targets {
            selected.clone()
        } else {
            let mut dirs = BTreeSet::new();
            for blk in &rec.blk_files {
                if let Some((first, _)) = blk.split_once('/')
                    && !first.is_empty()
                {
                    dirs.insert(first.to_owned());
                }
            }
            dirs.into_iter().collect()
        };
        if !targets.is_empty() {
            let labels: Vec<String> = targets.iter().map(|t| label_for(t)).collect();
            return (Some(labels.join(" · ")), false);
        }
    } else {
        match &rec.scope {
            SightScope::AllTanks => {
                return (
                    Some(rust_i18n::t!("manage.sight_scope_all").into_owned()),
                    false,
                );
            }
            SightScope::Vehicles(vs) if !vs.is_empty() => {
                let labels: Vec<String> = vs.iter().map(|v| label_for(v)).collect();
                return (Some(labels.join(" · ")), false);
            }
            SightScope::Vehicles(_) => {}
        }
    }

    match rec.blk_files.first() {
        Some(blk) => (Some(blk.clone()), true),
        None => (None, false),
    }
}

struct ModMetaLookup {
    display_name: String,
    enabled: bool,
    favorite: bool,
    tags: Vec<String>,
    source_url: Option<String>,
    preview_path: Option<PathBuf>,
    thumb_path: Option<PathBuf>,
    preview_dimensions: Option<[u32; 2]>,
}

pub(crate) fn evict_mod_preview_assets(
    old_snap: &AppSnapshot,
    new_snap: &AppSnapshot,
    kind: ModKind,
    mod_id: &str,
    cx: &mut App,
) {
    let mut paths: Vec<PathBuf> = Vec::with_capacity(4);
    for snap in [old_snap, new_snap] {
        if let Some(meta) = find_mod_meta(snap, kind, mod_id) {
            if let Some(p) = meta.preview_path {
                paths.push(p);
            }
            if let Some(p) = meta.thumb_path {
                paths.push(p);
            }
        }
    }
    paths.sort();
    paths.dedup();
    for path in paths {
        ImageSource::from(path).remove_asset(cx);
    }
}

fn find_mod_meta(snap: &AppSnapshot, kind: ModKind, mod_id: &str) -> Option<ModMetaLookup> {
    match kind {
        ModKind::Skin => snap
            .skins
            .items
            .iter()
            .find(|i| i.record.id == mod_id)
            .map(|i| ModMetaLookup {
                display_name: i.record.display_name.clone(),
                enabled: i.enabled,
                favorite: i.record.favorite,
                tags: i.record.tags.clone(),
                source_url: i.record.source_url.clone(),
                preview_path: i.preview_path.clone(),
                thumb_path: i.thumb_path.clone(),
                preview_dimensions: i.preview_dimensions,
            }),
        ModKind::Sound => snap
            .sounds
            .items
            .iter()
            .find(|i| i.record.id == mod_id)
            .map(|i| ModMetaLookup {
                display_name: i.record.display_name.clone(),
                enabled: i.enabled,
                favorite: i.record.favorite,
                tags: i.record.tags.clone(),
                source_url: i.record.source_url.clone(),
                preview_path: i.preview_path.clone(),
                thumb_path: i.thumb_path.clone(),
                preview_dimensions: i.preview_dimensions,
            }),
        ModKind::Sight => snap
            .sights
            .items
            .iter()
            .find(|i| i.record.id == mod_id)
            .map(|i| ModMetaLookup {
                display_name: i.record.display_name.clone(),
                enabled: i.enabled,
                favorite: i.record.favorite,
                tags: i.record.tags.clone(),
                source_url: i.record.source_url.clone(),
                preview_path: i.preview_path.clone(),
                thumb_path: i.thumb_path.clone(),
                preview_dimensions: i.preview_dimensions,
            }),
        ModKind::Hangar => snap
            .hangars
            .items
            .iter()
            .find(|i| i.record.id == mod_id)
            .map(|i| ModMetaLookup {
                display_name: i.record.display_name.clone(),
                enabled: i.enabled,
                favorite: i.record.favorite,
                tags: i.record.tags.clone(),
                source_url: i.record.source_url.clone(),
                preview_path: i.preview_path.clone(),
                thumb_path: i.thumb_path.clone(),
                preview_dimensions: i.preview_dimensions,
            }),
        ModKind::Mission => snap
            .missions
            .items
            .iter()
            .find(|i| i.record.id == mod_id)
            .map(|i| ModMetaLookup {
                display_name: i.record.display_name.clone(),
                enabled: i.enabled,
                favorite: i.record.favorite,
                tags: i.record.tags.clone(),
                source_url: i.record.source_url.clone(),
                preview_path: i.preview_path.clone(),
                thumb_path: i.thumb_path.clone(),
                preview_dimensions: i.preview_dimensions,
            }),
        ModKind::Localization => None,
    }
}

fn collect_unique_tags<'a>(iter: impl Iterator<Item = &'a String>) -> Vec<String> {
    let mut by_lower: BTreeMap<String, String> = BTreeMap::new();
    for tag in iter {
        let trimmed = tag.trim();
        if !trimmed.is_empty() {
            by_lower
                .entry(trimmed.to_lowercase())
                .or_insert_with(|| trimmed.to_owned());
        }
    }
    by_lower.into_values().collect()
}

/// Sorts `indices` into `items` using precomputed lowercase display-name keys
/// (Schwartzian transform) so sorting `N` records performs `O(N)` allocations
/// instead of `O(N log N)`.
fn sort_filtered_indices<T>(
    indices: &mut Vec<usize>,
    items: &[T],
    order: SortOrder,
    key: impl Fn(&T) -> (u64, &str, u64),
) {
    let mut keyed: Vec<(usize, u64, String, u64)> = indices
        .iter()
        .map(|&idx| {
            let (imported_at, name, byte_size) = key(&items[idx]);
            (idx, imported_at, name.to_lowercase(), byte_size)
        })
        .collect();
    keyed.sort_by(|a, b| match order {
        SortOrder::ImportedDesc => b.1.cmp(&a.1).then_with(|| a.2.cmp(&b.2)),
        SortOrder::NameAsc => a.2.cmp(&b.2).then_with(|| b.1.cmp(&a.1)),
        SortOrder::SizeDesc => b.3.cmp(&a.3).then_with(|| a.2.cmp(&b.2)),
    });
    indices.clear();
    indices.extend(keyed.into_iter().map(|(idx, _, _, _)| idx));
}

fn compute_grid_metrics(measured_width: f32, viewport_width: f32) -> (usize, f32) {
    let container_w = if measured_width > 120.0 {
        measured_width
    } else {
        (viewport_width - 252.0).clamp(480.0, 1064.0)
    };
    let cols = if container_w >= GRID_THREE_COL_MIN_CONTAINER_WIDTH_PX {
        3usize
    } else {
        2usize
    };
    let card_w = ((container_w - GRID_CARD_GAP_PX * (cols - 1) as f32) / cols as f32)
        .max(GRID_CARD_MIN_WIDTH_PX);
    let preview_h = (card_w * 5.0 / 4.0).round();
    (cols, preview_h)
}

fn card_container_color(enabled: bool, window: &Window, cx: &App) -> gpui::Hsla {
    if enabled {
        role_color(ColorRole::SurfaceContainerLow, window, cx)
    } else {
        role_color(ColorRole::SurfaceContainerLowest, window, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sort_filtered_indices_matches_all_orders_and_tiebreakers() {
        struct Entry {
            imported_at: u64,
            name: &'static str,
            byte_size: u64,
        }
        let items = vec![
            Entry {
                imported_at: 100,
                name: "zeta",
                byte_size: 500,
            },
            Entry {
                imported_at: 200,
                name: "Alpha",
                byte_size: 200,
            },
            Entry {
                imported_at: 200,
                name: "beta",
                byte_size: 500,
            },
        ];

        let mut by_imported = vec![0, 1, 2];
        sort_filtered_indices(&mut by_imported, &items, SortOrder::ImportedDesc, |e| {
            (e.imported_at, e.name, e.byte_size)
        });
        assert_eq!(by_imported, vec![1, 2, 0]);

        let mut by_name = vec![0, 1, 2];
        sort_filtered_indices(&mut by_name, &items, SortOrder::NameAsc, |e| {
            (e.imported_at, e.name, e.byte_size)
        });
        assert_eq!(by_name, vec![1, 2, 0]);

        let mut by_size = vec![0, 1, 2];
        sort_filtered_indices(&mut by_size, &items, SortOrder::SizeDesc, |e| {
            (e.imported_at, e.name, e.byte_size)
        });
        assert_eq!(by_size, vec![2, 0, 1]);
    }

    #[test]
    fn compute_grid_metrics_switches_two_vs_three_cols() {
        let (cols_narrow, h_narrow) = compute_grid_metrics(640.0, 900.0);
        assert_eq!(cols_narrow, 2);
        assert!(h_narrow > 350.0);

        let (cols_wide, h_wide) = compute_grid_metrics(1064.0, 1400.0);
        assert_eq!(cols_wide, 3);
        assert!(h_wide > 400.0);
    }
}
