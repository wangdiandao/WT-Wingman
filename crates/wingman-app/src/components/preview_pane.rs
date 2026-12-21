//! Unified `4:5` portrait SideSheet preview image component, full-window Lightbox modal, and
//! clipboard image extraction helper.
//!
//! Designed for WT-Wingman's `432px` SideSheets (`24px` built-in `Sheet` side padding -> exact
//! `384px` inner content width) and WT Live's vertical poster culture, matching Manage's exact
//! `4:5` portrait grid cards:
//! - **Uniform `4:5` portrait frame**: every populated preview uses a strictly uniform `480px`
//!   height (`384 × 480px` = exact `4:5`) with zero height jumping across items.
//! - **Portrait & square covers** (`width / height <= 1.15`, or unknown dimensions): rendered
//!   full-bleed edge-to-edge with [`ObjectFit::Cover`].
//! - **Landscape covers** (`width / height > 1.15`, e.g. `16:9` screenshots): rendered with
//!   [`ObjectFit::Contain`] centered over a subtle `SurfaceContainerHighest` backing so vehicles
//!   and scenes are never cropped left/right.
//! - **Zero-clutter empty state**: when no cover exists and `allow_edit` is `true`, renders a
//!   compact single-row action strip (`40px`) instead of an empty placeholder box; when
//!   `allow_edit` is `false`, renders nothing.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, ClipboardEntry, ClipboardItem, ExternalPaths, FocusHandle, Image, ImageFormat,
    ImageSource, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ObjectFit,
    ParentElement, Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    StyledImage as _, Window, anchored, black, deferred, div, img, point, px, white,
};
use gpui_base::TestSupportExt as _;
use gpui_material::foundation::ZLayer;
use gpui_material::theme::ColorRole;
use gpui_material::{Button, ControlSize, LinearProgress, Scrollbar, Tooltip};
use gpui_material_symbols::Symbol;

use crate::icons::symbol_icon;
use crate::theme::role_color;

/// Aspect-ratio threshold (`width / height`) separating portrait/square poster framing (`<= 1.15`,
/// full-bleed `Cover`) from landscape screenshot framing (`> 1.15`, `Contain` on subtle backing).
pub const PREVIEW_LANDSCAPE_RATIO_THRESHOLD: f32 = 1.15;

/// Strictly uniform `4:5` portrait frame height in pixels (`384 × 480px` inside a `432px`
/// SideSheet with `24px` built-in `Sheet` horizontal padding) applied to every populated SideSheet
/// preview.
pub const PREVIEW_FRAME_HEIGHT_PX: f32 = 480.0;

/// Corner radius in pixels applied to the preview image frame.
pub const PREVIEW_CORNER_RADIUS_PX: f32 = 14.0;

/// Minimum height in pixels of the compact single-row empty-state action strip.
pub const PREVIEW_EMPTY_STRIP_HEIGHT_PX: f32 = 40.0;

/// Aspect-ratio threshold (`height / width`) above which the Lightbox switches to a vertically
/// scrollable container so tall stitched collages stay legible at full width.
pub const LIGHTBOX_SCROLLABLE_TALL_RATIO: f32 = 1.6;

/// Image file extensions accepted for drag-and-drop and clipboard file-path paste.
pub const SUPPORTED_IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "gif"];

/// Safety cap (32 MiB) when reading an image file referenced by clipboard `ExternalPaths`.
const MAX_CLIPBOARD_IMAGE_FILE_BYTES: u64 = 32 * 1024 * 1024;

/// Action callback taking no payload.
pub type PreviewActionFn = Rc<dyn Fn(&mut Window, &mut App)>;

/// Callback invoked when a supported external image file is dropped onto the preview pane.
pub type PreviewDropFileFn = Rc<dyn Fn(PathBuf, &mut Window, &mut App)>;

/// Image source supported by [`render_preview_pane`] and [`render_preview_lightbox`].
#[derive(Debug, Clone)]
pub enum PreviewSource {
    /// Image file stored on disk.
    Path(PathBuf),
    /// In-memory encoded image bytes (PNG, JPEG, WebP, GIF, BMP, or SVG).
    Bytes(Arc<Vec<u8>>),
}

impl PreviewSource {
    /// Converts this source into a GPUI [`ImageSource`].
    pub fn to_image_source(&self) -> ImageSource {
        match self {
            Self::Path(path) => ImageSource::from(path.clone()),
            Self::Bytes(bytes) => {
                let format = detect_image_format(bytes);
                ImageSource::Image(Arc::new(Image::from_bytes(format, (**bytes).clone())))
            }
        }
    }
}

/// Adaptive fit mode selected for a `4:5` portrait preview image frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewObjectFit {
    /// Fill the `4:5` frame edge-to-edge (portrait & square posters, `width / height <= 1.15`,
    /// or unknown dimensions).
    Cover,
    /// Fit the entire landscape image (`width / height > 1.15`) inside the `4:5` frame without
    /// cropping left/right.
    Contain,
}

impl PreviewObjectFit {
    /// Converts this fit mode into GPUI's [`ObjectFit`].
    #[must_use]
    pub const fn to_gpui(self) -> ObjectFit {
        match self {
            Self::Cover => ObjectFit::Cover,
            Self::Contain => ObjectFit::Contain,
        }
    }
}

/// Resolved container height and fit mode for a `4:5` portrait preview image frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewFrameLayout {
    /// Uniform SideSheet frame height in logical pixels (`480.0`, exact `4:5` at `384px` width).
    pub height_px: f32,
    /// Image object-fit strategy ([`PreviewObjectFit::Cover`] for portrait/square `<= 1.15`,
    /// [`PreviewObjectFit::Contain`] for landscape `> 1.15`).
    pub object_fit: PreviewObjectFit,
    /// `true` when landscape `Contain` framing (`width / height > 1.15`) was chosen.
    pub is_landscape: bool,
}

/// Computes the uniform `4:5` SideSheet frame height (`480px`) and smart [`PreviewObjectFit`] from
/// optional pixel dimensions.
#[must_use]
pub fn resolve_preview_layout(dimensions: Option<[u32; 2]>) -> PreviewFrameLayout {
    let is_landscape = match dimensions {
        Some([w, h]) if w > 0 && h > 0 => (w as f32 / h as f32) > PREVIEW_LANDSCAPE_RATIO_THRESHOLD,
        _ => false,
    };

    if is_landscape {
        PreviewFrameLayout {
            height_px: PREVIEW_FRAME_HEIGHT_PX,
            object_fit: PreviewObjectFit::Contain,
            is_landscape: true,
        }
    } else {
        PreviewFrameLayout {
            height_px: PREVIEW_FRAME_HEIGHT_PX,
            object_fit: PreviewObjectFit::Cover,
            is_landscape: false,
        }
    }
}

/// Returns `true` when `dimensions` represent an ultra-tall portrait collage (`height / width >=
/// 1.6`) that benefits from vertical scrolling inside the Lightbox.
#[must_use]
pub fn is_tall_collage(dimensions: Option<[u32; 2]>) -> bool {
    match dimensions {
        Some([w, h]) if w > 0 && h > 0 => (h as f32 / w as f32) >= LIGHTBOX_SCROLLABLE_TALL_RATIO,
        _ => false,
    }
}

/// Returns `true` when `path` carries one of [`SUPPORTED_IMAGE_EXTENSIONS`] (ASCII
/// case-insensitive).
#[must_use]
pub fn is_supported_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            SUPPORTED_IMAGE_EXTENSIONS
                .iter()
                .any(|allowed| ext.eq_ignore_ascii_case(allowed))
        })
}

/// Returns the first path in `paths` that has a supported image file extension.
#[must_use]
pub fn first_supported_image_path(paths: &[PathBuf]) -> Option<PathBuf> {
    paths.iter().find(|p| is_supported_image_path(p)).cloned()
}

/// Detects the GPUI [`ImageFormat`] from leading magic bytes, defaulting to [`ImageFormat::Png`].
#[must_use]
pub fn detect_image_format(bytes: &[u8]) -> ImageFormat {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        ImageFormat::Png
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        ImageFormat::Jpeg
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        ImageFormat::Webp
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        ImageFormat::Gif
    } else if bytes.starts_with(b"BM") {
        ImageFormat::Bmp
    } else if bytes.starts_with(b"<svg") || bytes.starts_with(b"<?xml") {
        ImageFormat::Svg
    } else {
        ImageFormat::Png
    }
}

/// Extracts raw encoded image bytes from a GPUI [`ClipboardItem`].
///
/// Checks [`ClipboardEntry::Image`] first (on Windows, GPUI automatically normalizes `CF_DIB` into
/// valid BMP bytes). If no direct image entry is present, falls back to reading the first supported
/// image file from [`ClipboardEntry::ExternalPaths`] (such as copying an image file in File
/// Explorer), capped at 32 MiB.
#[must_use]
pub fn extract_clipboard_image_bytes(item: &ClipboardItem) -> Option<Vec<u8>> {
    for entry in &item.entries {
        if let ClipboardEntry::Image(image) = entry
            && !image.bytes.is_empty()
        {
            return Some(image.bytes.clone());
        }
    }

    for entry in &item.entries {
        if let ClipboardEntry::ExternalPaths(paths) = entry
            && let Some(image_path) = first_supported_image_path(paths.paths())
            && let Ok(meta) = std::fs::metadata(&image_path)
            && meta.is_file()
            && meta.len() > 0
            && meta.len() <= MAX_CLIPBOARD_IMAGE_FILE_BYTES
            && let Ok(bytes) = std::fs::read(&image_path)
            && !bytes.is_empty()
        {
            return Some(bytes);
        }
    }

    None
}

/// Reads encoded image bytes from the OS clipboard via GPUI's `cx.read_from_clipboard()`.
///
/// Supports both bitmap/encoded clipboard images (screenshots, browser "Copy Image") and copied
/// image files (`ExternalPaths` with `.png/.jpg/.jpeg/.webp/.bmp/.gif`). Returns `None` when the
/// clipboard does not contain an image or cannot be read.
#[must_use]
pub fn read_clipboard_image_bytes(cx: &App) -> Option<Vec<u8>> {
    let item = cx.read_from_clipboard()?;
    extract_clipboard_image_bytes(&item)
}

/// Localized labels used by [`render_preview_pane`] and [`render_preview_lightbox`].
///
/// Defaults to concise English copy so the component is immediately usable standalone; callers may
/// populate fields from `rust_i18n::t!`.
#[derive(Debug, Clone)]
pub struct PreviewPaneLabels {
    /// Empty-state button label for picking an image file.
    pub add_cover: SharedString,
    /// Tooltip / accessible label for replacing an existing cover image.
    pub replace_cover: SharedString,
    /// Empty-state button label for pasting from clipboard.
    pub paste_cover: SharedString,
    /// Tooltip text with shortcut hint shown on paste actions.
    pub paste_tooltip: SharedString,
    /// Compact action label for generating a cover from skin DDS textures.
    pub generate_dds: SharedString,
    /// Tooltip / accessible label for clearing the current cover image.
    pub clear_cover: SharedString,
    /// Tooltip / accessible label for opening the full-window Lightbox.
    pub open_lightbox: SharedString,
    /// Tooltip / accessible label for closing the full-window Lightbox.
    pub close_lightbox: SharedString,
    /// Accessible progress label shown while `busy` is `true`.
    pub busy: SharedString,
}

impl Default for PreviewPaneLabels {
    fn default() -> Self {
        Self {
            add_cover: "Add cover".into(),
            replace_cover: "Replace cover".into(),
            paste_cover: "Paste".into(),
            paste_tooltip: "Paste image (Ctrl+V)".into(),
            generate_dds: "From DDS".into(),
            clear_cover: "Clear cover".into(),
            open_lightbox: "Inspect cover".into(),
            close_lightbox: "Close".into(),
            busy: "Updating preview".into(),
        }
    }
}

/// Input properties for [`render_preview_pane`].
#[derive(Debug, Clone)]
pub struct PreviewPaneProps {
    /// Stable prefix used to derive unique GPUI [`gpui::ElementId`]s for every interactive node.
    pub id_prefix: SharedString,
    /// Optional image source (`Path` on disk or in-memory `Bytes`).
    pub source: Option<PreviewSource>,
    /// Optional `[width, height]` pixel dimensions used to pick landscape vs square/portrait
    /// framing.
    pub dimensions: Option<[u32; 2]>,
    /// When `true`, mutation buttons and drag-and-drop are disabled while viewing and opening the
    /// Lightbox remain enabled.
    pub is_locked: bool,
    /// When `true`, renders a subtle indeterminate progress bar and disables mutation actions.
    pub busy: bool,
    /// When `true` and no cover is set, shows a compact "From DDS" fallback button (for Skins).
    pub show_dds_fallback_action: bool,
    /// `true` in editable Detail SideSheets; `false` in read-only surfaces such as ImportSheet.
    pub allow_edit: bool,
    /// UI labels (defaults to concise English; callers may override with localized strings).
    pub labels: PreviewPaneLabels,
}

impl PreviewPaneProps {
    /// Constructs default read-only props with the given `id_prefix` and optional `source`.
    pub fn new(id_prefix: impl Into<SharedString>, source: Option<PreviewSource>) -> Self {
        Self {
            id_prefix: id_prefix.into(),
            source,
            dimensions: None,
            is_locked: false,
            busy: false,
            show_dds_fallback_action: false,
            allow_edit: false,
            labels: PreviewPaneLabels::default(),
        }
    }
}

/// Callbacks wired from a parent view into [`render_preview_pane`].
#[derive(Clone, Default)]
pub struct PreviewPaneCallbacks {
    /// Invoked when the user clicks Add / Replace cover to open a file picker.
    pub on_pick_file: Option<PreviewActionFn>,
    /// Invoked when the user clicks Paste to import an image from the clipboard.
    pub on_paste_clipboard: Option<PreviewActionFn>,
    /// Invoked when the user drops a supported image file onto the preview pane.
    pub on_drop_file: Option<PreviewDropFileFn>,
    /// Invoked when the user clicks the "From DDS" fallback action.
    pub on_generate_dds: Option<PreviewActionFn>,
    /// Invoked when the user clicks Clear to remove the current cover.
    pub on_clear: Option<PreviewActionFn>,
    /// Invoked when the user clicks the image or the Zoom/Lightbox button.
    pub on_open_lightbox: Option<PreviewActionFn>,
}

/// Renders the adaptive SideSheet preview pane.
///
/// - When `props.source` is `None` and `!props.allow_edit`, renders an empty zero-height element.
/// - When `props.source` is `None` and `props.allow_edit`, renders a sleek `40px` single-row
///   action strip accepting drag-and-drop image files.
/// - When `props.source` is `Some(_)`, renders the adaptively framed image (`231px` `Cover` for
///   landscape/unknown, `280px` `Contain` over `SurfaceContainerHighest` for square/portrait) with
///   high-contrast corner pill controls and drag-and-drop replacement support.
pub fn render_preview_pane(
    props: &PreviewPaneProps,
    callbacks: PreviewPaneCallbacks,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let Some(source) = props.source.as_ref() else {
        if !props.allow_edit {
            return div().into_any_element();
        }
        return render_empty_strip(props, callbacks, window, cx).into_any_element();
    };

    render_populated_frame(props, source, callbacks, window, cx).into_any_element()
}

fn render_empty_strip(
    props: &PreviewPaneProps,
    callbacks: PreviewPaneCallbacks,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let prefix = props.id_prefix.clone();
    let can_mutate = props.allow_edit && !props.is_locked && !props.busy;
    let disabled = props.is_locked || props.busy;

    let bg = role_color(ColorRole::SurfaceContainerLow, window, cx);
    let border_idle = role_color(ColorRole::OutlineVariant, window, cx).opacity(0.6);
    let border_drop = role_color(ColorRole::Primary, window, cx);
    let on_drop_file = callbacks.on_drop_file.clone();

    let mut actions = div().w_full().flex().items_center().flex_wrap().gap(px(4.));

    if let Some(on_pick) = callbacks.on_pick_file.clone() {
        actions = actions.child(
            Button::text(
                SharedString::from(format!("{prefix}-empty-add")),
                props.labels.add_cover.clone(),
            )
            .size(ControlSize::Small)
            .leading_icon(symbol_icon(Symbol::ADD_PHOTO_ALTERNATE))
            .disabled(disabled)
            .on_activate(move |window, cx| on_pick(window, cx)),
        );
    }

    if let Some(on_paste) = callbacks.on_paste_clipboard.clone() {
        let paste_btn = Button::text(
            SharedString::from(format!("{prefix}-empty-paste")),
            props.labels.paste_cover.clone(),
        )
        .size(ControlSize::Small)
        .leading_icon(symbol_icon(Symbol::CONTENT_PASTE))
        .disabled(disabled)
        .on_activate(move |window, cx| on_paste(window, cx));

        actions = actions.child(Tooltip::plain(
            SharedString::from(format!("{prefix}-empty-paste-tip")),
            paste_btn,
            props.labels.paste_tooltip.clone(),
        ));
    }

    if props.show_dds_fallback_action
        && let Some(on_dds) = callbacks.on_generate_dds.clone()
    {
        actions = actions.child(
            Button::text(
                SharedString::from(format!("{prefix}-empty-dds")),
                props.labels.generate_dds.clone(),
            )
            .size(ControlSize::Small)
            .leading_icon(symbol_icon(Symbol::AUTO_AWESOME))
            .disabled(disabled)
            .on_activate(move |window, cx| on_dds(window, cx)),
        );
    }

    div()
        .id(SharedString::from(format!("{prefix}-empty-strip")))
        .relative()
        .w_full()
        .min_h(px(PREVIEW_EMPTY_STRIP_HEIGHT_PX))
        .px(px(6.))
        .py(px(4.))
        .rounded(px(12.))
        .overflow_hidden()
        .bg(bg)
        .border_1()
        .border_color(border_idle)
        .flex()
        .items_center()
        .can_drop(move |any, _, _| {
            can_mutate
                && any
                    .downcast_ref::<ExternalPaths>()
                    .is_some_and(|paths| first_supported_image_path(paths.paths()).is_some())
        })
        .when(can_mutate, |el| {
            el.drag_over::<ExternalPaths>(move |style, _, _, _| {
                style.border_2().border_color(border_drop)
            })
        })
        .on_drop::<ExternalPaths>(move |paths, window, cx| {
            if !can_mutate {
                return;
            }
            if let (Some(cb), Some(image_path)) =
                (&on_drop_file, first_supported_image_path(paths.paths()))
            {
                cb(image_path, window, cx);
            }
        })
        .child(actions)
        .when(props.busy, |el| {
            el.child(
                div().absolute().left_0().right_0().bottom_0().child(
                    LinearProgress::new(
                        SharedString::from(format!("{prefix}-empty-busy")),
                        props.labels.busy.clone(),
                    )
                    .indeterminate(),
                ),
            )
        })
        .test_support()
}

fn render_populated_frame(
    props: &PreviewPaneProps,
    source: &PreviewSource,
    callbacks: PreviewPaneCallbacks,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let prefix = props.id_prefix.clone();
    let layout = resolve_preview_layout(props.dimensions);
    let can_mutate = props.allow_edit && !props.is_locked && !props.busy;

    let backing = role_color(ColorRole::SurfaceContainerHighest, window, cx);
    let border_drop = role_color(ColorRole::Primary, window, cx);
    let on_drop_file = callbacks.on_drop_file.clone();
    let on_open_lightbox_img = callbacks.on_open_lightbox.clone();
    let has_lightbox = callbacks.on_open_lightbox.is_some();

    let mut pill = div()
        .flex()
        .items_center()
        .gap(px(2.))
        .px(px(4.))
        .py(px(3.))
        .rounded_full()
        .bg(black().opacity(0.60));
    let mut has_pill_actions = false;

    if let Some(on_open) = callbacks.on_open_lightbox.clone() {
        has_pill_actions = true;
        pill = pill.child(scrim_icon_button(
            SharedString::from(format!("{prefix}-action-zoom")),
            Symbol::OPEN_IN_FULL,
            props.labels.open_lightbox.clone(),
            props.labels.open_lightbox.clone(),
            false,
            on_open,
        ));
    }

    if props.allow_edit && !props.is_locked {
        if let Some(on_pick) = callbacks.on_pick_file.clone() {
            has_pill_actions = true;
            pill = pill.child(scrim_icon_button(
                SharedString::from(format!("{prefix}-action-replace")),
                Symbol::ADD_PHOTO_ALTERNATE,
                props.labels.replace_cover.clone(),
                props.labels.replace_cover.clone(),
                props.busy,
                on_pick,
            ));
        }

        if let Some(on_paste) = callbacks.on_paste_clipboard.clone() {
            has_pill_actions = true;
            pill = pill.child(scrim_icon_button(
                SharedString::from(format!("{prefix}-action-paste")),
                Symbol::CONTENT_PASTE,
                props.labels.paste_cover.clone(),
                props.labels.paste_tooltip.clone(),
                props.busy,
                on_paste,
            ));
        }

        if let Some(on_clear) = callbacks.on_clear.clone() {
            has_pill_actions = true;
            pill = pill.child(scrim_icon_button(
                SharedString::from(format!("{prefix}-action-clear")),
                Symbol::DELETE,
                props.labels.clear_cover.clone(),
                props.labels.clear_cover.clone(),
                props.busy,
                on_clear,
            ));
        }
    }

    div()
        .id(SharedString::from(format!("{prefix}-frame")))
        .relative()
        .w_full()
        .h(px(layout.height_px))
        .rounded(px(PREVIEW_CORNER_RADIUS_PX))
        .overflow_hidden()
        .bg(backing)
        .can_drop(move |any, _, _| {
            can_mutate
                && any
                    .downcast_ref::<ExternalPaths>()
                    .is_some_and(|paths| first_supported_image_path(paths.paths()).is_some())
        })
        .when(can_mutate, |el| {
            el.drag_over::<ExternalPaths>(move |style, _, _, _| {
                style.border_2().border_color(border_drop)
            })
        })
        .on_drop::<ExternalPaths>(move |paths, window, cx| {
            if !can_mutate {
                return;
            }
            if let (Some(cb), Some(image_path)) =
                (&on_drop_file, first_supported_image_path(paths.paths()))
            {
                cb(image_path, window, cx);
            }
        })
        .child(
            div()
                .id(SharedString::from(format!("{prefix}-image-hit")))
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .when(has_lightbox, |el| el.cursor_pointer())
                .when_some(on_open_lightbox_img, |el, cb| {
                    el.on_click(move |_, window, cx| cb(window, cx))
                })
                .child(
                    img(source.to_image_source())
                        .id(SharedString::from(format!("{prefix}-image")))
                        .size_full()
                        .object_fit(layout.object_fit.to_gpui()),
                )
                .test_support(),
        )
        .when(has_pill_actions, |el| {
            el.child(div().absolute().top(px(8.)).right(px(8.)).child(pill))
        })
        .when(props.busy, |el| {
            el.child(
                div().absolute().left_0().right_0().bottom_0().child(
                    LinearProgress::new(
                        SharedString::from(format!("{prefix}-frame-busy")),
                        props.labels.busy.clone(),
                    )
                    .indeterminate(),
                ),
            )
        })
        .test_support()
}

fn scrim_icon_button(
    id: SharedString,
    symbol: Symbol,
    aria_label: SharedString,
    tooltip: SharedString,
    disabled: bool,
    on_click: PreviewActionFn,
) -> impl IntoElement {
    let tip_id = SharedString::from(format!("{id}-tip"));
    let icon_color = if disabled {
        white().opacity(0.45)
    } else {
        white().opacity(0.95)
    };

    let btn = gpui_base::Button::new(id)
        .role(Role::Button)
        .accessibility_label(aria_label)
        .size(px(28.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .when(!disabled, |el| {
            el.cursor_pointer()
                .hover(|s| s.bg(white().opacity(0.18)))
                .active(|s| s.bg(white().opacity(0.28)))
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| {
            if !disabled {
                on_click(window, cx);
            }
        })
        .child(symbol_icon(symbol).size(px(16.)).color_override(icon_color));

    Tooltip::plain(tip_id, btn, tooltip)
}

/// Input properties for [`render_preview_lightbox`].
#[derive(Clone)]
pub struct PreviewLightboxProps<'a> {
    /// Stable prefix used to derive unique [`gpui::ElementId`]s for the lightbox overlay.
    pub id_prefix: SharedString,
    /// Image source rendered inside the lightbox.
    pub source: &'a PreviewSource,
    /// Optional `[width, height]` pixel dimensions used to enable vertical scrolling for tall
    /// collages.
    pub dimensions: Option<[u32; 2]>,
    /// Optional focus handle bound on the backdrop so pressing `Escape` closes the lightbox.
    pub focus_handle: Option<&'a FocusHandle>,
    /// Optional vertical scroll handle used when displaying tall portrait collages.
    pub scroll: Option<&'a ScrollHandle>,
    /// Localized labels for lightbox controls.
    pub labels: PreviewPaneLabels,
}

impl<'a> PreviewLightboxProps<'a> {
    /// Creates default lightbox props for `source`.
    pub fn new(id_prefix: impl Into<SharedString>, source: &'a PreviewSource) -> Self {
        Self {
            id_prefix: id_prefix.into(),
            source,
            dimensions: None,
            focus_handle: None,
            scroll: None,
            labels: PreviewPaneLabels::default(),
        }
    }
}

/// Renders a full-window Lightbox modal overlay above SideSheets (`ZLayer::dialog(20)`).
///
/// - Dark backdrop scrim (`black().opacity(0.78)`) that closes when clicked or when `Escape` is
///   pressed (when `focus_handle` is focused).
/// - Standard images fit cleanly inside the viewport with [`ObjectFit::Contain`] and generous
///   padding.
/// - Tall portrait collages (`height / width >= 1.6`) open inside a vertically scrollable viewport
///   so fine details remain readable without shrinking to a narrow sliver.
/// - High-contrast top-right close button.
pub fn render_preview_lightbox(
    props: PreviewLightboxProps<'_>,
    on_close: PreviewActionFn,
    window: &Window,
    _cx: &App,
) -> AnyElement {
    let prefix = props.id_prefix;
    let viewport = window.viewport_size();
    let tall = is_tall_collage(props.dimensions);
    let image_source = props.source.to_image_source();

    let on_close_backdrop = Rc::clone(&on_close);
    let on_close_key = Rc::clone(&on_close);
    let on_close_btn = Rc::clone(&on_close);

    let max_w = (viewport.width - px(96.)).max(px(240.));
    let max_h = (viewport.height - px(96.)).max(px(180.));
    let scrollable_tall = tall
        && match props.dimensions {
            Some([w, h]) if w > 0 && h > 0 => (h as f32) > f32::from(max_h) * 1.25,
            _ => false,
        };

    let image_content: AnyElement = if scrollable_tall {
        let (scroll_width, rendered_height) = match props.dimensions {
            Some([w, h]) if w > 0 && h > 0 => {
                let natural_w = px(w as f32);
                let width = max_w
                    .min(px(920.))
                    .min(natural_w)
                    .max(px(200.).min(natural_w));
                let aspect = h as f32 / w as f32;
                (width, width * aspect)
            }
            _ => {
                let width = max_w.min(px(920.)).max(px(280.));
                (width, viewport.height * 1.6)
            }
        };

        let mut scroll_box = div()
            .id(SharedString::from(format!("{prefix}-lightbox-scroll")))
            .w(scroll_width)
            .h_full()
            .overflow_y_scroll()
            .rounded(px(12.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                img(image_source)
                    .id(SharedString::from(format!("{prefix}-lightbox-image")))
                    .w_full()
                    .h(rendered_height)
                    .object_fit(ObjectFit::Contain),
            );
        if let Some(handle) = props.scroll {
            scroll_box = scroll_box.track_scroll(handle);
        }

        div()
            .relative()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .child(scroll_box)
            .when_some(props.scroll, |el, handle| {
                el.child(Scrollbar::vertical(
                    SharedString::from(format!("{prefix}-lightbox-scrollbar")),
                    handle,
                ))
            })
            .into_any_element()
    } else {
        let (stage_w, stage_h) = match props.dimensions {
            Some([w, h]) if w > 0 && h > 0 => {
                let wf = w as f32;
                let hf = h as f32;
                let scale = (f32::from(max_w) / wf).min(f32::from(max_h) / hf).min(1.0);
                (px((wf * scale).max(1.0)), px((hf * scale).max(1.0)))
            }
            _ => (max_w, max_h),
        };

        div()
            .id(SharedString::from(format!("{prefix}-lightbox-stage")))
            .w(stage_w)
            .h(stage_h)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                img(image_source)
                    .id(SharedString::from(format!("{prefix}-lightbox-image")))
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            )
            .into_any_element()
    };

    let close_button =
        gpui_base::Button::new(SharedString::from(format!("{prefix}-lightbox-close")))
            .role(Role::Button)
            .accessibility_label(props.labels.close_lightbox.clone())
            .size(px(36.))
            .rounded_full()
            .bg(black().opacity(0.64))
            .border_1()
            .border_color(white().opacity(0.18))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(white().opacity(0.22)))
            .active(|s| s.bg(white().opacity(0.32)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, window, cx| on_close_btn(window, cx))
            .child(
                symbol_icon(Symbol::CLOSE)
                    .size(px(20.))
                    .color_override(white().opacity(0.95)),
            );

    let overlay = div()
        .id(SharedString::from(format!("{prefix}-lightbox-backdrop")))
        .w(viewport.width)
        .h(viewport.height)
        .p(px(40.))
        .bg(black().opacity(0.78))
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .when_some(props.focus_handle, |el, fh| el.track_focus(fh))
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            on_close_backdrop(window, cx);
        })
        .on_key_down(move |ev: &KeyDownEvent, window, cx| {
            if ev.keystroke.key == "escape" {
                cx.stop_propagation();
                on_close_key(window, cx);
            }
        })
        .child(image_content)
        .child(
            div()
                .absolute()
                .top(px(20.))
                .right(px(20.))
                .child(Tooltip::plain(
                    SharedString::from(format!("{prefix}-lightbox-close-tip")),
                    close_button,
                    props.labels.close_lightbox,
                )),
        )
        .test_support();

    deferred(anchored().position(point(px(0.), px(0.))).child(overlay))
        .with_priority(ZLayer::dialog(20).priority())
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui::{AppContext as _, Context, Render, TestAppContext, WindowAppearance, WindowOptions};
    use gpui_material::test::{TestAppContextExt as _, TestWindowExt as _};

    use super::*;
    use crate::theme::build_theme;

    /// Minimal valid 1x1 transparent PNG bytes.
    const SAMPLE_PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    #[test]
    fn resolve_preview_layout_uses_uniform_4_5_frame_and_1_15_fit_threshold() {
        // Landscape (> 1.15) -> uniform 480px Contain
        let widescreen = resolve_preview_layout(Some([1920, 1080]));
        assert_eq!(widescreen.height_px, PREVIEW_FRAME_HEIGHT_PX);
        assert_eq!(widescreen.object_fit, PreviewObjectFit::Contain);
        assert!(widescreen.is_landscape);

        let four_three = resolve_preview_layout(Some([1200, 900]));
        assert_eq!(four_three.height_px, PREVIEW_FRAME_HEIGHT_PX);
        assert_eq!(four_three.object_fit, PreviewObjectFit::Contain);
        assert!(four_three.is_landscape);

        // Portrait & square (<= 1.15) -> uniform 480px Cover
        let exact_threshold = resolve_preview_layout(Some([1150, 1000]));
        assert_eq!(exact_threshold.height_px, PREVIEW_FRAME_HEIGHT_PX);
        assert_eq!(exact_threshold.object_fit, PreviewObjectFit::Cover);
        assert!(!exact_threshold.is_landscape);

        let square = resolve_preview_layout(Some([1000, 1000]));
        assert_eq!(square.height_px, PREVIEW_FRAME_HEIGHT_PX);
        assert_eq!(square.object_fit, PreviewObjectFit::Cover);
        assert!(!square.is_landscape);

        let portrait = resolve_preview_layout(Some([1080, 1920]));
        assert_eq!(portrait.height_px, PREVIEW_FRAME_HEIGHT_PX);
        assert_eq!(portrait.object_fit, PreviewObjectFit::Cover);
        assert!(!portrait.is_landscape);

        // Unknown / zero dimensions -> uniform 480px Cover
        let unknown = resolve_preview_layout(None);
        assert_eq!(unknown.height_px, PREVIEW_FRAME_HEIGHT_PX);
        assert_eq!(unknown.object_fit, PreviewObjectFit::Cover);
        assert!(!unknown.is_landscape);

        let zero = resolve_preview_layout(Some([0, 100]));
        assert_eq!(zero.height_px, PREVIEW_FRAME_HEIGHT_PX);
        assert_eq!(zero.object_fit, PreviewObjectFit::Cover);
    }

    #[test]
    fn is_tall_collage_detects_vertical_stitched_covers() {
        assert!(!is_tall_collage(None));
        assert!(!is_tall_collage(Some([1920, 1080])));
        assert!(!is_tall_collage(Some([1000, 1000])));
        assert!(is_tall_collage(Some([1080, 1920])));
        assert!(is_tall_collage(Some([800, 2400])));
    }

    #[test]
    fn supported_image_extensions_filter_case_insensitively() {
        assert!(is_supported_image_path(Path::new("cover.PNG")));
        assert!(is_supported_image_path(Path::new("shot.jpeg")));
        assert!(is_supported_image_path(Path::new("thumb.WebP")));
        assert!(is_supported_image_path(Path::new("a.bmp")));
        assert!(is_supported_image_path(Path::new("anim.gif")));
        assert!(!is_supported_image_path(Path::new("skin.dds")));
        assert!(!is_supported_image_path(Path::new("archive.zip")));

        let found = first_supported_image_path(&[
            PathBuf::from("readme.txt"),
            PathBuf::from("preview.JPG"),
            PathBuf::from("other.png"),
        ]);
        assert_eq!(found, Some(PathBuf::from("preview.JPG")));
    }

    #[test]
    fn detect_image_format_recognizes_magic_headers() {
        assert_eq!(detect_image_format(SAMPLE_PNG), ImageFormat::Png);
        assert_eq!(
            detect_image_format(&[0xFF, 0xD8, 0xFF, 0xE0]),
            ImageFormat::Jpeg
        );
        assert_eq!(
            detect_image_format(b"RIFF\x24\x00\x00\x00WEBP"),
            ImageFormat::Webp
        );
        assert_eq!(detect_image_format(b"GIF89a..."), ImageFormat::Gif);
        assert_eq!(detect_image_format(b"BM\x00\x00"), ImageFormat::Bmp);
        assert_eq!(detect_image_format(b"unknown"), ImageFormat::Png);
    }

    #[test]
    fn extract_clipboard_image_bytes_handles_image_and_external_file() {
        let image_item = ClipboardItem {
            entries: vec![ClipboardEntry::Image(Image::from_bytes(
                ImageFormat::Png,
                SAMPLE_PNG.to_vec(),
            ))],
        };
        assert_eq!(
            extract_clipboard_image_bytes(&image_item).as_deref(),
            Some(SAMPLE_PNG)
        );

        let dir = tempfile::tempdir().unwrap();
        let img_path = dir.path().join("pasted.png");
        std::fs::write(&img_path, SAMPLE_PNG).unwrap();
        let file_item = ClipboardItem {
            entries: vec![ClipboardEntry::ExternalPaths(ExternalPaths(
                vec![img_path].into(),
            ))],
        };
        assert_eq!(
            extract_clipboard_image_bytes(&file_item).as_deref(),
            Some(SAMPLE_PNG)
        );

        let text_item = ClipboardItem::new_string("not an image".to_owned());
        assert_eq!(extract_clipboard_image_bytes(&text_item), None);
    }

    struct PreviewHarness {
        props: PreviewPaneProps,
        callbacks: PreviewPaneCallbacks,
        lightbox_open: bool,
        lightbox_focus: FocusHandle,
    }

    impl Render for PreviewHarness {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let on_close: PreviewActionFn = Rc::new({
                let entity = cx.entity().downgrade();
                move |_, cx| {
                    let _ = entity.update(cx, |this, cx| {
                        this.lightbox_open = false;
                        cx.notify();
                    });
                }
            });

            div()
                .w(px(410.))
                .p(px(12.))
                .child(render_preview_pane(
                    &self.props,
                    self.callbacks.clone(),
                    window,
                    cx,
                ))
                .when(self.lightbox_open, |el| {
                    if let Some(src) = self.props.source.as_ref() {
                        let mut lb = PreviewLightboxProps::new("test-preview", src);
                        lb.dimensions = self.props.dimensions;
                        lb.focus_handle = Some(&self.lightbox_focus);
                        el.child(render_preview_lightbox(lb, on_close, window, cx))
                    } else {
                        el
                    }
                })
        }
    }

    #[gpui::test]
    fn preview_pane_empty_read_only_vs_editable_and_populated_render(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_material::init(build_theme(WindowAppearance::Light), cx);
        });

        let picked = Rc::new(Cell::new(false));
        let lightbox_opened = Rc::new(Cell::new(false));

        // 1. Read-only empty renders no action strip
        let (handle, _) = cx.open_material_window(WindowOptions::default(), |_, cx| {
            let focus = cx.focus_handle();
            cx.new(|_| PreviewHarness {
                props: PreviewPaneProps::new("ro-empty", None),
                callbacks: PreviewPaneCallbacks::default(),
                lightbox_open: false,
                lightbox_focus: focus,
            })
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(
                window.try_find("ro-empty-empty-strip").is_none(),
                "read-only empty preview must not render an empty placeholder"
            );
        })
        .unwrap();

        // 2. Editable empty renders compact strip with Add / Paste / From DDS and fires pick callback
        let picked_clone = Rc::clone(&picked);
        let (edit_handle, _) = cx.open_material_window(WindowOptions::default(), |_, cx| {
            let focus = cx.focus_handle();
            let mut props = PreviewPaneProps::new("edit-empty", None);
            props.allow_edit = true;
            props.show_dds_fallback_action = true;
            cx.new(|_| PreviewHarness {
                props,
                callbacks: PreviewPaneCallbacks {
                    on_pick_file: Some(Rc::new(move |_, _| picked_clone.set(true))),
                    on_paste_clipboard: Some(Rc::new(|_, _| {})),
                    on_generate_dds: Some(Rc::new(|_, _| {})),
                    ..Default::default()
                },
                lightbox_open: false,
                lightbox_focus: focus,
            })
        });
        cx.update_window(edit_handle, |_, window, cx| {
            window.render_frame(cx);
            let strip = window.find("edit-empty-empty-strip");
            assert!(
                f32::from(strip.bounds().size.height) < 80.0,
                "empty strip must stay compact, got height {:?}",
                strip.bounds().size.height
            );
            assert!(window.try_find("edit-empty-empty-dds").is_some());
            window.click("edit-empty-empty-add", cx);
            window.render_frame(cx);
        })
        .unwrap();
        assert!(picked.get(), "clicking Add cover must fire on_pick_file");

        // 3. Populated portrait image renders uniform 480px (4:5) frame, hides mutate buttons when locked,
        //    still exposes zoom/lightbox button and opens/closes Lightbox.
        let lb_flag = Rc::clone(&lightbox_opened);
        let (pop_handle, _) = cx.open_material_window(WindowOptions::default(), |_, cx| {
            let focus = cx.focus_handle();
            let mut props = PreviewPaneProps::new(
                "pop-locked",
                Some(PreviewSource::Bytes(Arc::new(SAMPLE_PNG.to_vec()))),
            );
            props.dimensions = Some([1080, 1920]);
            props.allow_edit = true;
            props.is_locked = true;
            cx.new(|cx| {
                let weak = cx.entity().downgrade();
                PreviewHarness {
                    props,
                    callbacks: PreviewPaneCallbacks {
                        on_pick_file: Some(Rc::new(|_, _| {})),
                        on_clear: Some(Rc::new(|_, _| {})),
                        on_open_lightbox: Some(Rc::new(move |_, cx| {
                            lb_flag.set(true);
                            let _ = weak.update(cx, |this: &mut PreviewHarness, cx| {
                                this.lightbox_open = true;
                                cx.notify();
                            });
                        })),
                        ..Default::default()
                    },
                    lightbox_open: false,
                    lightbox_focus: focus,
                }
            })
        });
        cx.update_window(pop_handle, |_, window, cx| {
            window.render_frame(cx);
            let frame = window.find("pop-locked-frame");
            assert!(
                (f32::from(frame.bounds().size.height) - PREVIEW_FRAME_HEIGHT_PX).abs() < 1.5,
                "SideSheet preview frame height should be uniform 480px (4:5), got {:?}",
                frame.bounds().size.height
            );
            assert!(
                window.try_find("pop-locked-action-zoom").is_some(),
                "zoom button must remain available when locked"
            );
            assert!(
                window.try_find("pop-locked-action-clear").is_none(),
                "mutate buttons must be hidden when locked"
            );
            assert!(window.try_find("test-preview-lightbox-backdrop").is_none());

            // Click zoom button -> opens lightbox
            window.click("pop-locked-action-zoom", cx);
            window.render_frame(cx);
            assert!(
                window.try_find("test-preview-lightbox-backdrop").is_some(),
                "lightbox overlay must render after clicking zoom"
            );

            // Click close button -> dismisses lightbox
            window.click("test-preview-lightbox-close", cx);
            window.render_frame(cx);
            assert!(
                window.try_find("test-preview-lightbox-backdrop").is_none(),
                "lightbox overlay must dismiss after clicking close"
            );
        })
        .unwrap();
        assert!(lightbox_opened.get());
    }
}
