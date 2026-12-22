//! Material 3 Update Dialog presenting release CHANGELOG, Skip / Remind Later / Download actions,
//! streaming download progress, localized error feedback, and Windows NSIS installer handoff.

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Entity, InteractiveElement, ObjectFit, ParentElement, ScrollHandle,
    StatefulInteractiveElement, Styled, StyledImage as _, Window, div, img, px,
};
use gpui_material::theme::{ColorRole, TypeRole};
use gpui_material::{Button, ControlSize, Dialog, DialogState, LinearProgress, Scrollbar, Text};
use gpui_material_symbols::Symbol;
use wingman_core::{UpdateCheckResult, UpdateRuntimeState, UpdateStage, normalize_version_tag};

use crate::components::tonal_pill;
use crate::icons::{brand_logo_image, symbol_icon};
use crate::theme::role_color;

type ActionFn = Rc<dyn Fn(&mut Window, &mut App)>;

/// Callbacks wired from [`crate::shell::AppShell`] into [`render_update_dialog`].
#[derive(Clone)]
pub struct UpdateDialogCallbacks {
    /// Start downloading the matched Windows NSIS installer.
    pub on_download: ActionFn,
    /// Cancel an in-flight installer download.
    pub on_cancel_download: ActionFn,
    /// Launch the downloaded, SHA-256 verified installer and quit the app.
    pub on_install_now: ActionFn,
    /// Open the GitHub Releases page in the OS default browser.
    pub on_open_release_page: ActionFn,
    /// Persist the latest version as skipped and close the dialog.
    pub on_skip_version: ActionFn,
    /// Dismiss the dialog without skipping.
    pub on_close: ActionFn,
}

/// Returns `true` when an automatic startup check found a newer release that has neither been
/// skipped by the user nor prompted already in this session.
#[must_use]
pub fn should_auto_prompt_update(
    latest: Option<&UpdateCheckResult>,
    stage: &UpdateStage,
    triggered_automatically: bool,
    auto_check_updates: bool,
    skipped_version: Option<&str>,
    already_prompted: Option<&str>,
) -> bool {
    if !auto_check_updates || !triggered_automatically {
        return false;
    }
    if !matches!(
        stage,
        UpdateStage::Available | UpdateStage::ReadyToInstall { .. }
    ) {
        return false;
    }
    let Some(result) = latest else {
        return false;
    };
    if !result.has_update {
        return false;
    }
    let candidate = normalize_version_tag(&result.latest_version);
    if skipped_version.is_some_and(|s| normalize_version_tag(s) == candidate) {
        return false;
    }
    if already_prompted.is_some_and(|p| normalize_version_tag(p) == candidate) {
        return false;
    }
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UpdateErrorCategory {
    UacCancelled,
    Checksum,
    NoAsset,
    Disk,
    Network,
    Other,
}

fn classify_update_error(raw: &str) -> UpdateErrorCategory {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("shellexecutew failed with code 5")
        || lower.contains("shellexecutew failed with code 1223")
        || lower.contains("uac")
        || lower.contains("elevation")
        || lower.contains("cancelled by the user")
        || lower.contains("canceled by the user")
    {
        return UpdateErrorCategory::UacCancelled;
    }
    if lower.contains("sha-256")
        || lower.contains("sha256")
        || lower.contains("checksum")
        || lower.contains("digest")
    {
        return UpdateErrorCategory::Checksum;
    }
    if lower.contains("no windows nsis")
        || lower.contains("portable copies")
        || lower.contains("not found")
    {
        return UpdateErrorCategory::NoAsset;
    }
    if lower.contains("disk")
        || lower.contains("write installer")
        || lower.contains("create update directory")
        || lower.contains("finalize downloaded installer")
    {
        return UpdateErrorCategory::Disk;
    }
    if lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("http ")
        || lower.contains("request failed")
        || lower.contains("stream")
        || lower.contains("connect")
        || lower.contains("dns")
    {
        return UpdateErrorCategory::Network;
    }
    UpdateErrorCategory::Other
}

/// Formats a raw updater error string into concise localized user-facing copy.
#[must_use]
pub fn localized_update_error(raw: &str) -> String {
    match classify_update_error(raw) {
        UpdateErrorCategory::UacCancelled => {
            rust_i18n::t!("update_dialog.error_uac_cancelled").into_owned()
        }
        UpdateErrorCategory::Checksum => rust_i18n::t!("update_dialog.error_checksum").into_owned(),
        UpdateErrorCategory::NoAsset => rust_i18n::t!("update_dialog.error_no_asset").into_owned(),
        UpdateErrorCategory::Disk => rust_i18n::t!("update_dialog.error_disk").into_owned(),
        UpdateErrorCategory::Network => rust_i18n::t!("update_dialog.error_network").into_owned(),
        UpdateErrorCategory::Other => {
            rust_i18n::t!("update_dialog.error_other", detail = raw).into_owned()
        }
    }
}

fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= MIB {
        format!("{:.1} MB", b / MIB)
    } else if b >= KIB {
        format!("{:.0} KB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn format_iso_date(iso: &str) -> Option<&str> {
    let trimmed = iso.trim();
    if trimmed.len() >= 10 && trimmed.is_char_boundary(10) {
        Some(&trimmed[..10])
    } else if !trimmed.is_empty() {
        Some(trimmed)
    } else {
        None
    }
}

/// Renders the centered Material 3 Update Dialog.
pub fn render_update_dialog(
    state: &Entity<DialogState>,
    update_state: &UpdateRuntimeState,
    scroll: &ScrollHandle,
    callbacks: UpdateDialogCallbacks,
    window: &Window,
    cx: &App,
) -> Dialog {
    let current_ver = env!("CARGO_PKG_VERSION");
    let latest = update_state.latest.as_ref();
    let latest_ver = latest
        .map(|r| r.latest_version.as_str())
        .unwrap_or(current_ver);
    let published_date = latest
        .and_then(|r| r.published_at.as_deref())
        .and_then(format_iso_date);
    let has_installer = latest.is_some_and(|r| r.installer_asset.is_some());
    let release_notes = latest
        .and_then(|r| r.release_notes.as_deref())
        .unwrap_or("")
        .trim();

    let header = div()
        .w_full()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            div()
                .size(px(44.))
                .rounded(px(14.))
                .bg(role_color(ColorRole::PrimaryContainer, window, cx))
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .child(
                    img(brand_logo_image())
                        .size(px(28.))
                        .object_fit(ObjectFit::Contain),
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
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .child(Text::title_medium("WT-Wingman").color(ColorRole::OnSurface))
                        .child(tonal_pill(
                            &format!("v{current_ver} → v{latest_ver}"),
                            ColorRole::PrimaryContainer,
                            ColorRole::OnPrimaryContainer,
                            true,
                            window,
                            cx,
                        )),
                )
                .when_some(published_date, |col, date| {
                    col.child(
                        Text::new(
                            rust_i18n::t!("update_dialog.published_at", date = date).into_owned(),
                        )
                        .role(TypeRole::BodySmall)
                        .color(ColorRole::OnSurfaceVariant),
                    )
                }),
        );

    let notes_box = if !release_notes.is_empty() {
        let mut lines_col = div().w_full().flex().flex_col().gap(px(4.));
        for raw_line in release_notes.lines() {
            let line = raw_line.trim();
            if line.is_empty() {
                continue;
            }
            if let Some(heading) = line
                .strip_prefix("### ")
                .or_else(|| line.strip_prefix("## "))
                .or_else(|| line.strip_prefix("# "))
            {
                lines_col = lines_col.child(
                    div().pt(px(6.)).child(
                        Text::new(heading.trim().to_owned())
                            .role(TypeRole::TitleSmall)
                            .color(ColorRole::OnSurface),
                    ),
                );
            } else if let Some(bullet) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* "))
            {
                lines_col = lines_col.child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(6.))
                        .child(
                            Text::new("•")
                                .role(TypeRole::BodySmall)
                                .color(ColorRole::Primary),
                        )
                        .child(
                            div().flex_1().min_w_0().child(
                                Text::new(bullet.trim().to_owned())
                                    .role(TypeRole::BodySmall)
                                    .color(ColorRole::OnSurfaceVariant),
                            ),
                        ),
                );
            } else {
                lines_col = lines_col.child(
                    Text::new(line.to_owned())
                        .role(TypeRole::BodySmall)
                        .color(ColorRole::OnSurfaceVariant),
                );
            }
        }
        Some(
            div()
                .relative()
                .w_full()
                .max_h(px(220.))
                .rounded(px(12.))
                .bg(role_color(ColorRole::SurfaceContainerLow, window, cx))
                .border_1()
                .border_color(role_color(ColorRole::OutlineVariant, window, cx))
                .child(
                    div()
                        .id("update-dialog-notes-scroll")
                        .w_full()
                        .max_h(px(220.))
                        .overflow_y_scroll()
                        .track_scroll(scroll)
                        .p(px(12.))
                        .child(lines_col),
                )
                .child(Scrollbar::vertical("update-dialog-notes-scrollbar", scroll)),
        )
    } else {
        None
    };

    let stage_banner = match &update_state.stage {
        UpdateStage::Downloading {
            downloaded_bytes,
            total_bytes,
        } => {
            let ratio = total_bytes
                .filter(|&t| t > 0)
                .map(|t| (*downloaded_bytes as f32 / t as f32).clamp(0.0, 1.0));
            let label = match total_bytes {
                Some(t) if *t > 0 => {
                    let pct = ((*downloaded_bytes as f64 / *t as f64) * 100.0).round() as u32;
                    rust_i18n::t!(
                        "update_dialog.downloading_progress",
                        downloaded = format_bytes(*downloaded_bytes),
                        total = format_bytes(*t),
                        percent = pct
                    )
                    .into_owned()
                }
                _ => rust_i18n::t!(
                    "update_dialog.downloading_bytes",
                    downloaded = format_bytes(*downloaded_bytes)
                )
                .into_owned(),
            };
            let bar = match ratio {
                Some(v) => LinearProgress::new("update-download-progress", label.clone()).value(v),
                None => {
                    LinearProgress::new("update-download-progress", label.clone()).indeterminate()
                }
            };
            Some(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        Text::new(label)
                            .role(TypeRole::LabelMedium)
                            .color(ColorRole::OnSurfaceVariant),
                    )
                    .child(bar),
            )
        }
        UpdateStage::Verifying => Some(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    Text::new(rust_i18n::t!("update_dialog.verifying").into_owned())
                        .role(TypeRole::LabelMedium)
                        .color(ColorRole::OnSurfaceVariant),
                )
                .child(
                    LinearProgress::new(
                        "update-verify-progress",
                        rust_i18n::t!("update_dialog.verifying").into_owned(),
                    )
                    .indeterminate(),
                ),
        ),
        UpdateStage::ReadyToInstall { .. } => Some(
            div()
                .w_full()
                .px(px(12.))
                .py(px(10.))
                .rounded(px(10.))
                .bg(role_color(ColorRole::SecondaryContainer, window, cx))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    symbol_icon(Symbol::VERIFIED)
                        .size(px(18.))
                        .color_override(role_color(ColorRole::OnSecondaryContainer, window, cx)),
                )
                .child(
                    Text::new(rust_i18n::t!("update_dialog.ready_to_install").into_owned())
                        .role(TypeRole::BodySmall)
                        .color(ColorRole::OnSecondaryContainer),
                ),
        ),
        UpdateStage::Installing => Some(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    Text::new(rust_i18n::t!("update_dialog.installing").into_owned())
                        .role(TypeRole::LabelMedium)
                        .color(ColorRole::OnSurfaceVariant),
                )
                .child(
                    LinearProgress::new(
                        "update-install-progress",
                        rust_i18n::t!("update_dialog.installing").into_owned(),
                    )
                    .indeterminate(),
                ),
        ),
        UpdateStage::Failed { message } => Some(
            div()
                .w_full()
                .px(px(12.))
                .py(px(10.))
                .rounded(px(10.))
                .bg(role_color(ColorRole::ErrorContainer, window, cx))
                .flex()
                .items_start()
                .gap(px(8.))
                .child(
                    symbol_icon(Symbol::ERROR)
                        .size(px(18.))
                        .color_override(role_color(ColorRole::OnErrorContainer, window, cx)),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        Text::new(localized_update_error(message))
                            .role(TypeRole::BodySmall)
                            .color(ColorRole::OnErrorContainer),
                    ),
                ),
        ),
        _ => None,
    };

    let on_download = Rc::clone(&callbacks.on_download);
    let on_cancel_download = Rc::clone(&callbacks.on_cancel_download);
    let on_install_now = Rc::clone(&callbacks.on_install_now);
    let on_open_release_page = Rc::clone(&callbacks.on_open_release_page);
    let on_skip_version = Rc::clone(&callbacks.on_skip_version);
    let on_close = Rc::clone(&callbacks.on_close);

    let actions_row = match &update_state.stage {
        UpdateStage::Downloading { .. } => div()
            .w_full()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .child(
                Button::outlined(
                    "update-dialog-cancel-download",
                    rust_i18n::t!("update_dialog.cancel_download").into_owned(),
                )
                .size(ControlSize::Small)
                .on_activate(move |window, cx| on_cancel_download(window, cx)),
            ),
        UpdateStage::Verifying | UpdateStage::Installing => div().w_full(),
        UpdateStage::ReadyToInstall { .. } => div()
            .w_full()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .child(
                Button::text(
                    "update-dialog-later-ready",
                    rust_i18n::t!("update_dialog.remind_later").into_owned(),
                )
                .size(ControlSize::Small)
                .on_activate(move |window, cx| on_close(window, cx)),
            )
            .child(
                Button::filled(
                    "update-dialog-install-now",
                    rust_i18n::t!("update_dialog.install_and_restart").into_owned(),
                )
                .size(ControlSize::Small)
                .leading_icon(symbol_icon(Symbol::SYSTEM_UPDATE_ALT))
                .on_activate(move |window, cx| on_install_now(window, cx)),
            ),
        _ => {
            let mut row = div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    Button::text(
                        "update-dialog-skip",
                        rust_i18n::t!("update_dialog.skip_version").into_owned(),
                    )
                    .size(ControlSize::Small)
                    .on_activate(move |window, cx| on_skip_version(window, cx)),
                );

            let mut right = div().flex().items_center().gap(px(8.)).child(
                Button::text(
                    "update-dialog-later",
                    rust_i18n::t!("update_dialog.remind_later").into_owned(),
                )
                .size(ControlSize::Small)
                .on_activate(move |window, cx| on_close(window, cx)),
            );

            if has_installer {
                right = right.child(
                    Button::filled(
                        "update-dialog-download",
                        rust_i18n::t!("update_dialog.download_and_install").into_owned(),
                    )
                    .size(ControlSize::Small)
                    .leading_icon(symbol_icon(Symbol::DOWNLOAD))
                    .on_activate(move |window, cx| on_download(window, cx)),
                );
            } else {
                right = right.child(
                    Button::filled(
                        "update-dialog-open-release",
                        rust_i18n::t!("update_dialog.open_release_page").into_owned(),
                    )
                    .size(ControlSize::Small)
                    .leading_icon(symbol_icon(Symbol::OPEN_IN_NEW))
                    .on_activate(move |window, cx| on_open_release_page(window, cx)),
                );
            }

            if matches!(update_state.stage, UpdateStage::Failed { .. }) && has_installer {
                let open_fallback = Rc::clone(&callbacks.on_open_release_page);
                right = right.child(
                    Button::outlined(
                        "update-dialog-fallback-release",
                        rust_i18n::t!("update_dialog.open_release_page").into_owned(),
                    )
                    .size(ControlSize::Small)
                    .on_activate(move |window, cx| open_fallback(window, cx)),
                );
            }

            row = row.child(right);
            row
        }
    };

    let body = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(header)
        .when_some(notes_box, |col, notes| col.child(notes))
        .when_some(stage_banner, |col, banner| col.child(banner))
        .child(actions_row);

    Dialog::new(
        "wingman-update-dialog",
        state,
        rust_i18n::t!("update_dialog.title").into_owned(),
    )
    .width(px(520.))
    .body_content(move |_, _| body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_prompt_gate_respects_enabled_skipped_and_session_dedup() {
        let update = UpdateCheckResult {
            current_version: "0.1.0".into(),
            latest_version: "0.2.0".into(),
            has_update: true,
            release_url: "https://github.com/wangdiandao/WT-Wingman/releases/tag/v0.2.0".into(),
            release_notes: Some("notes".into()),
            published_at: None,
            installer_asset: None,
        };

        assert!(should_auto_prompt_update(
            Some(&update),
            &UpdateStage::Available,
            true,
            true,
            None,
            None,
        ));
        assert!(!should_auto_prompt_update(
            Some(&update),
            &UpdateStage::Available,
            true,
            false,
            None,
            None,
        ));
        assert!(!should_auto_prompt_update(
            Some(&update),
            &UpdateStage::Available,
            true,
            true,
            Some("v0.2.0"),
            None,
        ));
        assert!(!should_auto_prompt_update(
            Some(&update),
            &UpdateStage::Available,
            true,
            true,
            None,
            Some("0.2.0"),
        ));
        assert!(!should_auto_prompt_update(
            Some(&update),
            &UpdateStage::Available,
            false,
            true,
            None,
            None,
        ));
    }

    #[test]
    fn classifies_update_errors() {
        assert_eq!(
            classify_update_error("ShellExecuteW failed with code 5"),
            UpdateErrorCategory::UacCancelled
        );
        assert_eq!(
            classify_update_error("installer SHA-256 mismatch: expected aaa, got bbb"),
            UpdateErrorCategory::Checksum
        );
        assert_eq!(
            classify_update_error("installer download returned HTTP 502"),
            UpdateErrorCategory::Network
        );
    }
}
