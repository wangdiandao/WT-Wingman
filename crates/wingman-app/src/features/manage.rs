//! Manage feature view with:
//! - Left-aligned connected pill `ButtonGroup` category switcher (`Skins` / `Audio` / `Sights` / `Text` / `Hangars` / `Missions`)
//! - Right-aligned Playset Dropdown Menu (`Vanilla`, user playsets with trailing delete button, divider, `New Playset`)
//! - Filter chips (`All` / `Enabled` / `Disabled`) and `SplitButton` Import controls (Archives / Folder / Adopt UserSkins)
//! - Strictly real-data-only uniform fixed-height 2-column Material 3 `Card` grids (Skins, Sights, Localization, Hangars, Missions)
//!   and a compact single-column draggable priority list for Sounds.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, Animation, AnimationExt as _, AnyElement, App, AppContext as _, Bounds, Context,
    CursorStyle, ElementId, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Pixels, Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, px,
};
use gpui_base::TestSupportExt as _;
use gpui_material::theme::{ColorRole, CornerRole, LogicalEdges};
use gpui_material::{
    Banner, Button, ButtonColors, ButtonGroup, ButtonGroupItem, ButtonGroupSelection,
    ButtonGroupWidth, ButtonShape, ButtonVariant, Card, CardColors, ControlSize, DialogState,
    Divider, EmptyView, IconButton, MenuItem, Scrollbar, SemanticTone, SplitButton, Switch, Text,
    TextFieldEvent, TextFieldState, ToggleButton, Tooltip,
};
use gpui_material_symbols::Symbol;
use wingman_core::{
    HangarRecord, HangarViewItem, LocPackDiffPreview, MissionRecord, MissionViewItem, ModKind,
    SightRecord, SightScope, SightViewItem, SkinViewItem, SoundViewItem,
};

use crate::components::playset_menu::{
    PlaysetMenuActions, PlaysetMenuOptions, render_playset_menu,
};
use crate::components::resource_detail_sheet::{
    ResourceDetailCallbacks, ResourceDetailKind, ResourceDetailSession,
    render_resource_detail_sheet,
};
use crate::components::sight_detail_sheet::{
    SightDetailCallbacks, SightDetailSession, render_sight_detail_sheet,
};
use crate::components::skin_detail_sheet::{
    SkinDetailCallbacks, SkinDetailSession, render_skin_detail_sheet,
};
use crate::components::sound_detail_sheet::{
    SoundDetailCallbacks, SoundDetailSession, render_effective_banks_sheet,
    render_sound_detail_sheet,
};
use crate::components::{
    TOOLBAR_CONTROL_HEIGHT_PX, render_toolbar_search_field, tonal_pill_with_id,
};
use crate::features::localization::{LocToastFn, LocalizationCallbacks, LocalizationView};
use crate::icons::symbol_icon;
use crate::store::{
    AppStore, ManageCategory, StatusFilter, fix_skin_extensions_on_core, format_bytes,
    format_core_error, inspect_hangar_on_core, inspect_mission_on_core, inspect_sight_on_core,
    inspect_skin_on_core, mark_sound_verified_on_core, patch_sight_match_exp_class_on_core,
    rename_mod_on_core, set_sound_bank_disabled_on_core, update_sight_targets_on_core,
};
use crate::theme::{role_color, warning_dot_color};

/// Inner height of every 2-column grid card (`102px` inner + `32px` padding + `2px` border = `136px` total).
const GRID_CARD_INNER_HEIGHT_PX: f32 = 102.0;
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
/// Small forgiving vertical margin below the last enabled sound row before the disabled section
/// begins rejecting drags (`4px`, well above the divider and first disabled row).
const SOUND_ENABLED_DROP_MARGIN_PX: f32 = 4.0;

/// Action callback taking no payload.
pub type ManageActionFn = Rc<dyn Fn(&mut Window, &mut App)>;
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
    /// Scan `<WT_ROOT>/UserSkins/` and adopt unmanaged skins.
    pub on_adopt_skins: ManageActionFn,
    /// Scan effective `UserSights/` and adopt unmanaged sights.
    pub on_adopt_sights: ManageActionFn,
    /// Scan `<WT_ROOT>/sound/mod/` and adopt unmanaged `.bank` files.
    pub on_adopt_sounds: ManageActionFn,
    /// Scan `<WT_ROOT>/UserMissions/` and adopt unmanaged missions.
    pub on_adopt_missions: ManageActionFn,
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

#[derive(Debug, Clone, Copy)]
struct CardInteractionState {
    is_read_only: bool,
    delete_disabled: bool,
}

/// Mod management workspace backed by [`AppStore`].
pub struct ManageView {
    store: Entity<AppStore>,
    category: ManageCategory,
    filter: StatusFilter,
    playset_menu_open: bool,
    scroll: ScrollHandle,
    playset_actions: PlaysetMenuActions,
    callbacks: ManageCallbacks,
    localization: Entity<LocalizationView>,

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

    // Live search + shared inline rename field for whichever modal detail sheet is open
    search_input: Entity<TextFieldState>,
    detail_rename_input: Entity<TextFieldState>,

    // Scoped docked Sight Detail SideSheet state (strictly owned by ManageView)
    sight_detail_sheet: Entity<DialogState>,
    sight_detail_scroll: ScrollHandle,
    sight_detail_search_input: Entity<TextFieldState>,
    sight_detail_session: Option<SightDetailSession>,

    // Scoped floating Skin Detail SideSheet state
    skin_detail_sheet: Entity<DialogState>,
    skin_detail_scroll: ScrollHandle,
    skin_detail_session: Option<SkinDetailSession>,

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
        let sight_detail_sheet = cx.new(DialogState::new);
        let sight_detail_search_input = cx.new(|cx| TextFieldState::new(window, cx));
        let skin_detail_sheet = cx.new(DialogState::new);
        let sound_detail_sheet = cx.new(DialogState::new);
        let sound_effective_sheet = cx.new(DialogState::new);
        let resource_detail_sheet = cx.new(DialogState::new);
        let subscriptions = vec![
            cx.subscribe_in(
                &search_input,
                window,
                |this, _, event: &TextFieldEvent, _, cx| {
                    if matches!(event, TextFieldEvent::Change) {
                        this.clear_sound_drag();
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
                &sight_detail_search_input,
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
            on_toast: Rc::clone(&callbacks.on_toast),
        };
        let localization = cx.new({
            let store = store.clone();
            move |cx| LocalizationView::new(store, loc_callbacks, window, cx)
        });
        Self {
            store,
            category: initial_category,
            filter: StatusFilter::All,
            playset_menu_open: false,
            scroll: ScrollHandle::new(),
            playset_actions,
            callbacks,
            localization,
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
            sight_detail_sheet,
            sight_detail_scroll: ScrollHandle::new(),
            sight_detail_search_input,
            sight_detail_session: None,
            skin_detail_sheet,
            skin_detail_scroll: ScrollHandle::new(),
            skin_detail_session: None,
            sound_detail_sheet,
            sound_detail_scroll: ScrollHandle::new(),
            sound_detail_session: None,
            sound_effective_sheet,
            sound_effective_scroll: ScrollHandle::new(),
            resource_detail_sheet,
            resource_detail_scroll: ScrollHandle::new(),
            resource_detail_session: None,
            _subscriptions: subscriptions,
        }
    }

    fn close_all_detail_sheets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sight_detail_session = None;
        self.skin_detail_session = None;
        self.sound_detail_session = None;
        self.resource_detail_session = None;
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

    fn open_sight_detail(
        &mut self,
        record: SightRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let core = self.store.read(cx).core_handle();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let sight_id = record.id.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { inspect_sight_on_core(&core, &sight_id) })
                .await;

            let _ = weak.update_in(cx, |view, window, cx| match res {
                Ok(details) => {
                    view.close_all_detail_sheets(window, cx);
                    let session = SightDetailSession::from_record(&record, details);
                    let init_name = session.display_name.clone();
                    view.detail_rename_input.update(cx, |input, cx| {
                        input.set_value(init_name, window, cx);
                    });
                    view.sight_detail_search_input.update(cx, |input, cx| {
                        input.set_value("", window, cx);
                    });
                    view.sight_detail_session = Some(session);
                    view.sight_detail_sheet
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
                    view.detail_rename_input.update(cx, |input, cx| {
                        input.set_value(init_name, window, cx);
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
        let Some(sess) = self.sound_detail_session.as_mut() else {
            return;
        };
        if sess.saving {
            return;
        }
        let sound_id = sess.sound_id.clone();
        sess.saving = true;
        cx.notify();

        let store = self.store.clone();
        let on_toast = Rc::clone(&self.callbacks.on_toast);
        let bank_for_bg = bank_name.clone();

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
                if let Some(s) = view.sound_detail_session.as_mut() {
                    s.saving = false;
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
                .spawn(
                    async move { inspect_hangar_on_core(&core, &hangar_id, playset_id.as_deref()) },
                )
                .await;

            let _ = weak.update_in(cx, |view, window, cx| match res {
                Ok(details) => {
                    view.close_all_detail_sheets(window, cx);
                    let init_name = record.display_name.clone();
                    view.detail_rename_input.update(cx, |input, cx| {
                        input.set_value(init_name, window, cx);
                    });
                    view.resource_detail_session = Some(ResourceDetailSession {
                        mod_id: record.id,
                        display_name: record.display_name,
                        byte_size: record.byte_size,
                        kind: ResourceDetailKind::Hangar(details),
                        saving: false,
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
                    view.resource_detail_session = Some(ResourceDetailSession {
                        mod_id: record.id,
                        display_name: record.display_name,
                        byte_size: record.byte_size,
                        kind: ResourceDetailKind::Mission(details),
                        saving: false,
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
            self.scroll.set_offset(gpui::Point::default());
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
                        view.category = next;
                        view.filter = StatusFilter::All;
                        view.scroll.set_offset(gpui::Point::default());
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
        has_game_dir: bool,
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
            container: Some(role_color(ColorRole::SurfaceContainerHigh, window, cx)),
            content: Some(role_color(ColorRole::OnSurfaceVariant, window, cx)),
            checked_container: Some(role_color(ColorRole::SecondaryContainer, window, cx)),
            checked_content: Some(role_color(ColorRole::OnSecondaryContainer, window, cx)),
            ..ButtonColors::default()
        };
        let filter_padding = LogicalEdges::new(0., 14., 0., 14.);

        let make_filter_btn = |id: &'static str,
                               label: String,
                               selected: bool,
                               target: StatusFilter,
                               weak: gpui::WeakEntity<Self>| {
            ToggleButton::tonal(id, label, selected)
                .size(ControlSize::Small)
                .height(px(TOOLBAR_CONTROL_HEIGHT_PX))
                .shape(ButtonShape::Round)
                .content_padding(filter_padding)
                .colors(filter_colors)
                .when(selected, |btn| {
                    btn.leading_icon(symbol_icon(Symbol::CHECK).size(px(16.)))
                })
                .on_change(move |_, _, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        if view.filter != target {
                            view.filter = target;
                            view.clear_sound_drag();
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

        if has_game_dir {
            let adopt_entry: Option<(&'static str, String, ManageActionFn)> = match self.category {
                ManageCategory::Skins => Some((
                    "manage-adopt-skins",
                    rust_i18n::t!("manage.adopt_skins").into_owned(),
                    Rc::clone(&self.callbacks.on_adopt_skins),
                )),
                ManageCategory::Sights => Some((
                    "manage-adopt-sights",
                    rust_i18n::t!("manage.adopt_sights").into_owned(),
                    Rc::clone(&self.callbacks.on_adopt_sights),
                )),
                ManageCategory::Sounds => Some((
                    "manage-adopt-sounds",
                    rust_i18n::t!("manage.adopt_sounds").into_owned(),
                    Rc::clone(&self.callbacks.on_adopt_sounds),
                )),
                ManageCategory::Missions => Some((
                    "manage-adopt-missions",
                    rust_i18n::t!("manage.adopt_missions").into_owned(),
                    Rc::clone(&self.callbacks.on_adopt_missions),
                )),
                ManageCategory::Localization | ManageCategory::Hangars => None,
            };
            if let Some((item_id, label, on_adopt_menu)) = adopt_entry {
                import_menu_items.push(MenuItem::divider("manage-import-divider"));
                import_menu_items.push(
                    MenuItem::new(item_id, label)
                        .leading(|| symbol_icon(Symbol::FOLDER_OPEN).size(px(18.)))
                        .on_activate(move |window, cx| on_adopt_menu(window, cx)),
                );
            }
        }

        let is_sounds = self.category == ManageCategory::Sounds;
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

        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(8.))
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
                    .child(div().w(px(220.)).child(search_field)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(is_sounds, |row| {
                        row.child(
                            Button::tonal(
                                "manage-sound-effective-map",
                                rust_i18n::t!("manage.sound_detail.effective_map_btn").into_owned(),
                            )
                            .size(ControlSize::Small)
                            .height(px(TOOLBAR_CONTROL_HEIGHT_PX))
                            .leading_icon(symbol_icon(Symbol::GRAPHIC_EQ))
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
                        SplitButton::new(
                            "manage-import-split",
                            rust_i18n::t!("manage.import_action").into_owned(),
                            rust_i18n::t!("manage.import_more_label").into_owned(),
                            import_menu_items,
                        )
                        .variant(ButtonVariant::FilledTonal)
                        .size(ControlSize::Small)
                        .height(px(TOOLBAR_CONTROL_HEIGHT_PX))
                        .menu_anchor(Anchor::TopRight)
                        .leading_icon(symbol_icon(Symbol::UPLOAD))
                        .on_activate(move |window, cx| on_files_primary(window, cx)),
                    ),
            )
    }

    /// Shared fixed-height 2-column grid card container ensuring 100% identical height (`136px`)
    /// and flush-aligned bottom action rows across Skins, Sights, Hangars, and Missions.
    #[allow(clippy::too_many_arguments)]
    fn render_grid_card(
        &self,
        card_id: SharedString,
        title: String,
        subtitle: Option<String>,
        subtitle_monospace: bool,
        badges: Vec<AnyElement>,
        controls: impl IntoElement,
        on_header_click: Option<ManageActionFn>,
        enabled: bool,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let card_bg = card_container_color(enabled, window, cx);
        let title_role = if enabled {
            ColorRole::OnSurface
        } else {
            ColorRole::OnSurfaceVariant
        };
        let badge_row = div()
            .flex()
            .items_center()
            .flex_nowrap()
            .gap(px(6.))
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .children(badges);

        let header_id = SharedString::from(format!("{card_id}-header"));
        let subtitle_id = SharedString::from(format!("{card_id}-subtitle"));
        let header = div()
            .id(header_id)
            .flex()
            .flex_col()
            .gap(px(4.))
            .min_w_0()
            .when_some(on_header_click, |hdr, on_click| {
                hdr.cursor_pointer()
                    .on_click(move |_, window, cx| on_click(window, cx))
            })
            .child(
                Text::title_small(title)
                    .color(title_role)
                    .truncate_to_container(),
            )
            .when_some(subtitle, |col, sub| {
                col.child(
                    Text::label_medium(sub)
                        .id(subtitle_id)
                        .monospace(subtitle_monospace)
                        .color(ColorRole::OnSurfaceVariant)
                        .truncate_to_container(),
                )
            });

        let group_name = SharedString::from(format!("{card_id}-grp"));
        Card::elevated(card_id)
            .shape(CornerRole::Large.shape())
            .content_padding(LogicalEdges::all(16.))
            .gap(px(0.))
            .colors(CardColors {
                container: Some(card_bg),
                ..CardColors::default()
            })
            .child(
                div()
                    .group(group_name)
                    .w_full()
                    .h(px(GRID_CARD_INNER_HEIGHT_PX))
                    .flex()
                    .flex_col()
                    .justify_between()
                    .min_w_0()
                    .overflow_hidden()
                    .child(header)
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .min_w_0()
                            .child(badge_row)
                            .child(controls),
                    ),
            )
            .into_any_element()
    }

    /// Skins Card: ONLY real fields (display name, localized vehicle names, byte size, details,
    /// reveal, delete, switch — no `.blk` file count or extra status clutter). Clicking the
    /// header or details button opens the docked Skin Detail `SideSheet`.
    fn render_skin_card(
        &self,
        item: &SkinViewItem,
        state: CardInteractionState,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rec = &item.record;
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

        let weak_btn = cx.entity().downgrade();
        let item_for_btn = item.clone();
        let details_tip = rust_i18n::t!("manage.skin_details_action").into_owned();
        let details_a11y =
            rust_i18n::t!("manage.skin_details_btn_label", name = rec.display_name).into_owned();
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
                    .child(Tooltip::plain(
                        SharedString::from(format!("tip-skin-detail-{}", rec.id)),
                        IconButton::standard(
                            SharedString::from(format!("skin-detail-btn-{}", rec.id)),
                            details_a11y,
                            symbol_icon(Symbol::TUNE),
                        )
                        .size(ControlSize::ExtraSmall)
                        .on_activate(move |window, cx| {
                            let _ = weak_btn.update(cx, |view, cx| {
                                view.open_skin_detail(item_for_btn.clone(), window, cx);
                            });
                        }),
                        details_tip,
                    ))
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
                item.enabled,
                state,
            ));

        let weak_hdr = cx.entity().downgrade();
        let item_for_hdr = item.clone();
        let on_hdr: ManageActionFn = Rc::new(move |window, cx| {
            let _ = weak_hdr.update(cx, |view, cx| {
                view.open_skin_detail(item_for_hdr.clone(), window, cx);
            });
        });

        self.render_grid_card(
            SharedString::from(format!("skin-card-{}", rec.id)),
            rec.display_name.clone(),
            subtitle,
            false,
            badges,
            controls,
            Some(on_hdr),
            item.enabled,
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
    fn render_sound_row(
        &self,
        item: &SoundViewItem,
        state: CardInteractionState,
        enabled_ids_snapshot: &[String],
        enabled_position: Option<(usize, usize)>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rec = &item.record;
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

        // Stop MouseDown propagation on the right-side controls so clicking Move / Details /
        // Reveal / Delete / Switch never initiates a card drag.
        let weak_btn = cx.entity().downgrade();
        let item_for_btn = item.clone();
        let details_tip = rust_i18n::t!("manage.sound_details_action").into_owned();
        let details_a11y =
            rust_i18n::t!("manage.sound_details_btn_label", name = rec.display_name).into_owned();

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
        let controls = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(4.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .opacity(0.65)
                    .group_hover(row_group.clone(), |s| s.opacity(1.0))
                    .when_some(move_controls, |row, mv| row.child(mv))
                    .child(Tooltip::plain(
                        SharedString::from(format!("tip-sound-detail-{}", rec.id)),
                        IconButton::standard(
                            SharedString::from(format!("sound-detail-btn-{}", rec.id)),
                            details_a11y,
                            symbol_icon(Symbol::TUNE),
                        )
                        .size(ControlSize::ExtraSmall)
                        .on_activate(move |window, cx| {
                            let _ = weak_btn.update(cx, |view, cx| {
                                view.open_sound_detail(&item_for_btn, window, cx);
                            });
                        }),
                        details_tip,
                    ))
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
                item.enabled,
                state,
            ));

        let row_content = div()
            .group(row_group)
            .w_full()
            .h(px(SOUND_ROW_INNER_HEIGHT_PX))
            .flex()
            .items_center()
            .gap(px(12.))
            .min_w_0()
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
            )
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

    /// Sights Card: ONLY clean real fields (display name, single `.blk` filename when
    /// applicable, byte size, details, reveal, delete, switch — no `.blk` file count or
    /// scope/vehicle badges). Clicking the header or details button opens the scoped Sight Detail
    /// `SideSheet`.
    fn render_sight_card(
        &self,
        item: &SightViewItem,
        state: CardInteractionState,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rec = &item.record;

        let blk_subtitle = (rec.blk_files.len() == 1).then(|| rec.blk_files[0].clone());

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

        let weak_btn = cx.entity().downgrade();
        let rec_for_btn = rec.clone();
        let details_tip = rust_i18n::t!("manage.sight_details_action").into_owned();
        let details_a11y =
            rust_i18n::t!("manage.sight_details_btn_label", name = rec.display_name).into_owned();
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
                    .child(Tooltip::plain(
                        SharedString::from(format!("tip-sight-detail-{}", rec.id)),
                        IconButton::standard(
                            SharedString::from(format!("sight-detail-btn-{}", rec.id)),
                            details_a11y,
                            symbol_icon(Symbol::TUNE),
                        )
                        .size(ControlSize::ExtraSmall)
                        .on_activate(move |window, cx| {
                            let _ = weak_btn.update(cx, |view, cx| {
                                view.open_sight_detail(rec_for_btn.clone(), window, cx);
                            });
                        }),
                        details_tip,
                    ))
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
                item.enabled,
                state,
            ));

        let weak_hdr = cx.entity().downgrade();
        let rec_for_hdr = rec.clone();
        let on_hdr: ManageActionFn = Rc::new(move |window, cx| {
            let _ = weak_hdr.update(cx, |view, cx| {
                view.open_sight_detail(rec_for_hdr.clone(), window, cx);
            });
        });

        self.render_grid_card(
            SharedString::from(format!("sight-card-{}", rec.id)),
            rec.display_name.clone(),
            blk_subtitle,
            true,
            badges,
            controls,
            Some(on_hdr),
            item.enabled,
            window,
            cx,
        )
    }

    /// Hangars Card: ONLY clean real fields (display name, entry `.blk` filename, byte size,
    /// details, reveal, delete, switch — no custom-assets tag; backend enforces single-active
    /// hangar per playset).
    fn render_hangar_card(
        &self,
        item: &HangarViewItem,
        state: CardInteractionState,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rec = &item.record;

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

        let weak_btn = cx.entity().downgrade();
        let rec_for_btn = rec.clone();
        let details_tip = rust_i18n::t!("manage.hangar_details_action").into_owned();
        let details_a11y =
            rust_i18n::t!("manage.hangar_details_btn_label", name = rec.display_name).into_owned();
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
                    .child(Tooltip::plain(
                        SharedString::from(format!("tip-hangar-detail-{}", rec.id)),
                        IconButton::standard(
                            SharedString::from(format!("hangar-detail-btn-{}", rec.id)),
                            details_a11y,
                            symbol_icon(Symbol::TUNE),
                        )
                        .size(ControlSize::ExtraSmall)
                        .on_activate(move |window, cx| {
                            let _ = weak_btn.update(cx, |view, cx| {
                                view.open_hangar_detail(rec_for_btn.clone(), window, cx);
                            });
                        }),
                        details_tip,
                    ))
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
                item.enabled,
                state,
                window,
                cx,
            ));

        let weak_hdr = cx.entity().downgrade();
        let rec_for_hdr = rec.clone();
        let on_hdr: ManageActionFn = Rc::new(move |window, cx| {
            let _ = weak_hdr.update(cx, |view, cx| {
                view.open_hangar_detail(rec_for_hdr.clone(), window, cx);
            });
        });

        self.render_grid_card(
            SharedString::from(format!("hangar-card-{}", rec.id)),
            rec.display_name.clone(),
            Some(rec.entry_blk.clone()),
            true,
            badges,
            controls,
            Some(on_hdr),
            item.enabled,
            window,
            cx,
        )
    }

    /// Missions Card: ONLY clean real fields (display name, single `.blk` filename when
    /// applicable, byte size, details, reveal, delete, switch — no `.blk` file count or redundant
    /// localization badge).
    fn render_mission_card(
        &self,
        item: &MissionViewItem,
        state: CardInteractionState,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rec = &item.record;

        let blk_subtitle = (rec.mission_blks.len() == 1).then(|| rec.mission_blks[0].clone());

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

        let weak_btn = cx.entity().downgrade();
        let rec_for_btn = rec.clone();
        let details_tip = rust_i18n::t!("manage.mission_details_action").into_owned();
        let details_a11y =
            rust_i18n::t!("manage.mission_details_btn_label", name = rec.display_name).into_owned();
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
                    .child(Tooltip::plain(
                        SharedString::from(format!("tip-mission-detail-{}", rec.id)),
                        IconButton::standard(
                            SharedString::from(format!("mission-detail-btn-{}", rec.id)),
                            details_a11y,
                            symbol_icon(Symbol::TUNE),
                        )
                        .size(ControlSize::ExtraSmall)
                        .on_activate(move |window, cx| {
                            let _ = weak_btn.update(cx, |view, cx| {
                                view.open_mission_detail(rec_for_btn.clone(), window, cx);
                            });
                        }),
                        details_tip,
                    ))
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
                item.enabled,
                state,
            ));

        let weak_hdr = cx.entity().downgrade();
        let rec_for_hdr = rec.clone();
        let on_hdr: ManageActionFn = Rc::new(move |window, cx| {
            let _ = weak_hdr.update(cx, |view, cx| {
                view.open_mission_detail(rec_for_hdr.clone(), window, cx);
            });
        });

        self.render_grid_card(
            SharedString::from(format!("mission-card-{}", rec.id)),
            rec.display_name.clone(),
            blk_subtitle,
            true,
            badges,
            controls,
            Some(on_hdr),
            item.enabled,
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
    ) -> impl IntoElement {
        let on_toggle = Rc::clone(&self.callbacks.on_toggle_mod);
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
                on_toggle(
                    kind,
                    id_toggle.clone(),
                    name_toggle.clone(),
                    checked,
                    window,
                    cx,
                );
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
        cx: &App,
    ) -> impl IntoElement {
        let on_toggle = Rc::clone(&self.callbacks.on_toggle_mod);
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
                    on_toggle(
                        ModKind::Hangar,
                        id_toggle.clone(),
                        name_toggle.clone(),
                        !enabled,
                        window,
                        cx,
                    );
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
}

impl Render for ManageView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (snap, manage_playset_id, is_locked, active_snap) = {
            let s = self.store.read(cx);
            (
                s.manage_snapshot().clone(),
                s.manage_playset_id().map(str::to_owned),
                s.is_manage_playset_locked(),
                s.snapshot().clone(),
            )
        };
        let ov = &snap.overview;
        let is_viewing_vanilla = manage_playset_id.is_none();
        let is_read_only = is_viewing_vanilla || is_locked;
        let has_game_dir = ov.game_dir.is_some();
        let game_running = ov.game_running;
        let filter = self.filter;
        let search_query = self.search_input.read(cx).value().trim().to_lowercase();
        let has_search = !search_query.is_empty();
        let matches_str = |s: &str| s.to_lowercase().contains(&search_query);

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

        enum ManageItems {
            Grid(Vec<AnyElement>),
            Sounds {
                enabled: Vec<AnyElement>,
                disabled: Vec<AnyElement>,
            },
        }

        let (total_in_cat, items): (usize, ManageItems) = match self.category {
            ManageCategory::Skins => {
                let active_ids: BTreeSet<&str> = if game_running && !is_locked {
                    active_snap
                        .skins
                        .items
                        .iter()
                        .filter(|i| i.enabled)
                        .map(|i| i.record.id.as_str())
                        .collect()
                } else {
                    BTreeSet::new()
                };
                (
                    snap.skins.total_count,
                    ManageItems::Grid(
                        snap.skins
                            .items
                            .iter()
                            .filter(|item| {
                                filter.matches(item.enabled)
                                    && (!has_search
                                        || matches_str(&item.record.display_name)
                                        || matches_str(item.record.effective_deploy_folder())
                                        || item.record.vehicle_ids.iter().any(|v| matches_str(v))
                                        || item
                                            .vehicle_display_names
                                            .iter()
                                            .any(|v| matches_str(v))
                                        || item.record.blk_files.iter().any(|b| matches_str(b)))
                            })
                            .map(|item| {
                                let state = CardInteractionState {
                                    is_read_only,
                                    delete_disabled: is_read_only
                                        || (game_running
                                            && active_ids.contains(item.record.id.as_str())),
                                };
                                self.render_skin_card(item, state, window, cx)
                            })
                            .collect(),
                    ),
                )
            }
            ManageCategory::Sounds => {
                let active_ids: BTreeSet<&str> = if game_running && !is_locked {
                    active_snap
                        .sounds
                        .items
                        .iter()
                        .filter(|i| i.enabled)
                        .map(|i| i.record.id.as_str())
                        .collect()
                } else {
                    BTreeSet::new()
                };

                let sound_matches = |item: &&SoundViewItem| -> bool {
                    !has_search
                        || matches_str(&item.record.display_name)
                        || item.record.bank_files.iter().any(|b| matches_str(b))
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

                // If enabled IDs diverged externally during an active drag, cancel drag cleanly.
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

                (
                    snap.sounds.total_count,
                    ManageItems::Sounds {
                        enabled: enabled_rows,
                        disabled: disabled_rows,
                    },
                )
            }
            ManageCategory::Sights => {
                let active_ids: BTreeSet<&str> = if game_running && !is_locked {
                    active_snap
                        .sights
                        .items
                        .iter()
                        .filter(|i| i.enabled)
                        .map(|i| i.record.id.as_str())
                        .collect()
                } else {
                    BTreeSet::new()
                };
                (
                    snap.sights.total_count,
                    ManageItems::Grid(
                        snap.sights
                            .items
                            .iter()
                            .filter(|item| {
                                filter.matches(item.enabled)
                                    && (!has_search
                                        || matches_str(&item.record.display_name)
                                        || item.record.blk_files.iter().any(|b| matches_str(b))
                                        || match &item.record.scope {
                                            SightScope::AllTanks => false,
                                            SightScope::Vehicles(vs) => {
                                                vs.iter().any(|v| matches_str(v))
                                            }
                                        })
                            })
                            .map(|item| {
                                let state = CardInteractionState {
                                    is_read_only,
                                    delete_disabled: is_read_only
                                        || (game_running
                                            && active_ids.contains(item.record.id.as_str())),
                                };
                                self.render_sight_card(item, state, window, cx)
                            })
                            .collect(),
                    ),
                )
            }
            ManageCategory::Localization => (0, ManageItems::Grid(Vec::new())),
            ManageCategory::Hangars => {
                let active_hangar_id = if game_running && !is_locked {
                    active_snap.hangars.active_hangar_id.as_deref()
                } else {
                    None
                };
                (
                    snap.hangars.total_count,
                    ManageItems::Grid(
                        snap.hangars
                            .items
                            .iter()
                            .filter(|item| {
                                filter.matches(item.enabled)
                                    && (!has_search
                                        || matches_str(&item.record.display_name)
                                        || matches_str(&item.record.entry_blk)
                                        || item
                                            .record
                                            .mission_blk
                                            .as_deref()
                                            .is_some_and(matches_str))
                            })
                            .map(|item| {
                                let state = CardInteractionState {
                                    is_read_only,
                                    delete_disabled: is_read_only
                                        || (game_running
                                            && active_hangar_id == Some(item.record.id.as_str())),
                                };
                                self.render_hangar_card(item, state, window, cx)
                            })
                            .collect(),
                    ),
                )
            }
            ManageCategory::Missions => {
                let active_ids: BTreeSet<&str> = if game_running && !is_locked {
                    active_snap
                        .missions
                        .items
                        .iter()
                        .filter(|i| i.enabled)
                        .map(|i| i.record.id.as_str())
                        .collect()
                } else {
                    BTreeSet::new()
                };
                (
                    snap.missions.total_count,
                    ManageItems::Grid(
                        snap.missions
                            .items
                            .iter()
                            .filter(|item| {
                                filter.matches(item.enabled)
                                    && (!has_search
                                        || matches_str(&item.record.display_name)
                                        || item.record.mission_blks.iter().any(|b| matches_str(b)))
                            })
                            .map(|item| {
                                let state = CardInteractionState {
                                    is_read_only,
                                    delete_disabled: is_read_only
                                        || (game_running
                                            && active_ids.contains(item.record.id.as_str())),
                                };
                                self.render_mission_card(item, state, window, cx)
                            })
                            .collect(),
                    ),
                )
            }
        };

        let is_empty = match &items {
            ManageItems::Grid(cards) => cards.is_empty(),
            ManageItems::Sounds { enabled, disabled } => enabled.is_empty() && disabled.is_empty(),
        };

        let content_area: AnyElement = if is_empty {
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
                if has_game_dir {
                    let adopt_btn: Option<(String, ManageActionFn)> = match self.category {
                        ManageCategory::Skins => Some((
                            rust_i18n::t!("manage.adopt_skins").into_owned(),
                            Rc::clone(&self.callbacks.on_adopt_skins),
                        )),
                        ManageCategory::Sights => Some((
                            rust_i18n::t!("manage.adopt_sights").into_owned(),
                            Rc::clone(&self.callbacks.on_adopt_sights),
                        )),
                        ManageCategory::Sounds => Some((
                            rust_i18n::t!("manage.adopt_sounds").into_owned(),
                            Rc::clone(&self.callbacks.on_adopt_sounds),
                        )),
                        ManageCategory::Missions => Some((
                            rust_i18n::t!("manage.adopt_missions").into_owned(),
                            Rc::clone(&self.callbacks.on_adopt_missions),
                        )),
                        ManageCategory::Localization | ManageCategory::Hangars => None,
                    };
                    if let Some((label, on_adopt)) = adopt_btn {
                        empty_view = empty_view.secondary_action(
                            Button::tonal("manage-empty-adopt-btn", label)
                                .size(ControlSize::Small)
                                .leading_icon(symbol_icon(Symbol::FOLDER_OPEN))
                                .on_activate(move |window, cx| on_adopt(window, cx)),
                        );
                    }
                }
            }

            div()
                .w_full()
                .py(px(48.))
                .child(empty_view)
                .into_any_element()
        } else {
            match items {
                ManageItems::Grid(cards) => {
                    let mut col = div().w_full().flex().flex_col().gap(px(14.));
                    let mut iter = cards.into_iter();
                    while let Some(left) = iter.next() {
                        let right = iter.next();
                        let row = div()
                            .w_full()
                            .flex()
                            .items_stretch()
                            .gap(px(14.))
                            .child(div().flex_1().min_w_0().child(left))
                            .child(match right {
                                Some(card) => div().flex_1().min_w_0().child(card),
                                None => div().flex_1().min_w_0(),
                            });
                        col = col.child(row);
                    }
                    col.into_any_element()
                }
                ManageItems::Sounds { enabled, disabled } => {
                    let has_enabled = !enabled.is_empty();
                    let has_disabled = !disabled.is_empty();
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
                                .children(enabled);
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
                        .children(disabled)
                        .into_any_element()
                }
            }
        };

        let enabled_in_cat = match self.category {
            ManageCategory::Skins => snap.skins.enabled_count,
            ManageCategory::Sounds => snap.sounds.enabled_count,
            ManageCategory::Sights => snap.sights.enabled_count,
            ManageCategory::Localization => 0,
            ManageCategory::Hangars => snap.hangars.enabled_count,
            ManageCategory::Missions => snap.missions.enabled_count,
        };
        let show_sound_stale_banner =
            self.category == ManageCategory::Sounds && snap.sounds.stale_count > 0;
        let stale_sound_count = snap.sounds.stale_count;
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
                    .gap(px(16.))
                    .child(self.render_filter_bar(
                        has_game_dir,
                        total_in_cat,
                        enabled_in_cat,
                        window,
                        cx,
                    ))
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

        let sight_detail_locked = game_running
            && self.sight_detail_session.as_ref().is_some_and(|sess| {
                active_snap
                    .sights
                    .items
                    .iter()
                    .any(|item| item.enabled && item.record.id == sess.sight_id)
            });

        let weak_detail = cx.entity().downgrade();
        let detail_reveal_cb = Rc::clone(&self.callbacks.on_reveal_mod);
        let detail_sight_id = self
            .sight_detail_session
            .as_ref()
            .map(|s| s.sight_id.clone());
        let sight_detail_callbacks = SightDetailCallbacks {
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
                            cx.notify();
                        }
                    });
                })
            },
        };

        let sight_detail_sheet = render_sight_detail_sheet(
            &self.sight_detail_sheet,
            self.sight_detail_session.as_ref(),
            &ov.vehicle_names,
            sight_detail_locked,
            &self.detail_rename_input,
            &self.sight_detail_search_input,
            &self.sight_detail_scroll,
            sight_detail_callbacks,
            window,
            cx,
        );

        let skin_detail_locked = game_running
            && self.skin_detail_session.as_ref().is_some_and(|sess| {
                active_snap
                    .skins
                    .items
                    .iter()
                    .any(|item| item.enabled && item.record.id == sess.skin_id)
            });
        let skin_reveal_cb = Rc::clone(&self.callbacks.on_reveal_mod);
        let detail_skin_id = self.skin_detail_session.as_ref().map(|s| s.skin_id.clone());
        let skin_detail_callbacks = SkinDetailCallbacks {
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
                        view.skin_detail_sheet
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
                            .skin_detail_session
                            .as_ref()
                            .is_some_and(|s| !s.saving && !s.renaming)
                        {
                            view.skin_detail_session = None;
                            cx.notify();
                        }
                    });
                })
            },
        };
        let skin_detail_sheet = render_skin_detail_sheet(
            &self.skin_detail_sheet,
            self.skin_detail_session.as_ref(),
            skin_detail_locked,
            &self.detail_rename_input,
            &self.skin_detail_scroll,
            skin_detail_callbacks,
            window,
            cx,
        );

        let sound_reveal_cb = Rc::clone(&self.callbacks.on_reveal_mod);
        let detail_sound_id = self
            .sound_detail_session
            .as_ref()
            .map(|s| s.sound_id.clone());
        let sound_detail_callbacks = SoundDetailCallbacks {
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
                            cx.notify();
                        }
                    });
                })
            },
        };
        let sound_detail_sheet = render_sound_detail_sheet(
            &self.sound_detail_sheet,
            self.sound_detail_session.as_ref(),
            &snap.sounds,
            ov.game_version.as_deref(),
            is_read_only,
            false,
            &self.detail_rename_input,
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

        let resource_reveal_cb = Rc::clone(&self.callbacks.on_reveal_mod);
        let detail_resource_ref = self
            .resource_detail_session
            .as_ref()
            .map(|s| (s.mod_kind(), s.mod_id.clone()));
        let resource_detail_callbacks = ResourceDetailCallbacks {
            on_rename: {
                let weak = weak_detail.clone();
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| view.rename_resource_detail(window, cx));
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
                        view.resource_detail_sheet
                            .update(cx, |d, cx| d.close(window, cx));
                        cx.notify();
                    });
                })
            },
            on_closed: {
                let weak = weak_detail;
                Rc::new(move |_, _, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        if view
                            .resource_detail_session
                            .as_ref()
                            .is_some_and(|s| !s.saving)
                        {
                            view.resource_detail_session = None;
                            cx.notify();
                        }
                    });
                })
            },
        };
        let resource_detail_sheet = render_resource_detail_sheet(
            &self.resource_detail_sheet,
            self.resource_detail_session.as_ref(),
            false,
            &self.detail_rename_input,
            &self.resource_detail_scroll,
            resource_detail_callbacks,
            window,
            cx,
        );

        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .min_h_0()
            // Top bar: Left-aligned category switcher + Right-aligned Playset dropdown menu
            .child(top_bar)
            // Scrollable cards area with native interactive Material 3 scrollbar
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(scroll_body)
                    .child(Scrollbar::vertical("manage-scrollbar", &self.scroll)),
            )
            .child(sight_detail_sheet)
            .child(skin_detail_sheet)
            .child(sound_detail_sheet)
            .child(sound_effective_sheet)
            .child(resource_detail_sheet)
    }
}

fn card_container_color(enabled: bool, window: &Window, cx: &App) -> gpui::Hsla {
    if enabled {
        role_color(ColorRole::SurfaceContainerLow, window, cx)
    } else {
        role_color(ColorRole::SurfaceContainerLowest, window, cx)
    }
}
