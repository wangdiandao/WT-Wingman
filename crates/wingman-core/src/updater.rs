//! Pluggable application update checker, streaming NSIS installer downloader with mandatory
//! SHA-256 verification, and Windows NSIS installer launcher targeting GitHub Releases.

use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::CoreError;

/// Canonical GitHub repository URL for WT-Wingman.
pub const DEFAULT_GITHUB_REPO_URL: &str = "https://github.com/wangdiandao/WT-Wingman";

/// Short `owner/repo` slug displayed in the Settings About section.
pub const DEFAULT_GITHUB_REPO_SLUG: &str = "wangdiandao/WT-Wingman";

/// Default GitHub Releases API endpoint for WT-Wingman.
pub const DEFAULT_GITHUB_RELEASES_URL: &str =
    "https://api.github.com/repos/wangdiandao/WT-Wingman/releases/latest";

/// Default human-facing GitHub Releases page for WT-Wingman.
pub const DEFAULT_GITHUB_RELEASES_PAGE: &str = "https://github.com/wangdiandao/WT-Wingman/releases";

const UPDATE_CHECK_TIMEOUT: Duration = Duration::from_secs(15);
const UPDATE_DOWNLOAD_CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const UPDATE_DOWNLOAD_READ_TIMEOUT: Duration = Duration::from_secs(30);
const UPDATE_DOWNLOAD_MAX_RETRIES: usize = 3;
const UPDATE_CHECKSUM_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_UPDATE_BODY_BYTES: u64 = 1024 * 1024;
const MAX_CHECKSUM_BODY_BYTES: u64 = 256 * 1024;
/// Upper safety cap for downloaded installer binaries (512 MiB).
pub const MAX_INSTALLER_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(100);
const DEFAULT_UPDATE_USER_AGENT: &str = concat!("wt-wingman/", env!("CARGO_PKG_VERSION"));
static PART_FILE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Downloadable installer asset resolved from an upstream GitHub Release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateAsset {
    /// Original release asset file name (e.g. `WT-Wingman-0.1.0-windows-x64-setup.exe`).
    pub name: String,
    /// Direct download URL for the installer binary.
    pub download_url: String,
    /// Optional content size in bytes reported by GitHub Releases.
    #[serde(default)]
    pub size_bytes: Option<u64>,
    /// Optional expected lowercase SHA-256 hex digest (from GitHub asset digest metadata).
    #[serde(default)]
    pub sha256: Option<String>,
    /// Optional URL to a sibling `.sha256` or `SHA256SUMS.txt` checksum manifest asset.
    #[serde(default)]
    pub checksum_url: Option<String>,
}

/// Result of checking for a newer WT-Wingman release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateCheckResult {
    /// Currently running application semantic version (without leading `v`).
    pub current_version: String,
    /// Latest release semantic version reported upstream (without leading `v`).
    pub latest_version: String,
    /// `true` when `latest_version` is strictly newer than `current_version`.
    pub has_update: bool,
    /// Human-clickable URL to the release page or downloads page.
    pub release_url: String,
    /// Optional Markdown/plain-text release notes (CHANGELOG).
    pub release_notes: Option<String>,
    /// Optional ISO-8601 publication timestamp reported by GitHub Releases.
    pub published_at: Option<String>,
    /// Optional matched native Windows NSIS installer asset for one-click in-app updates.
    #[serde(default)]
    pub installer_asset: Option<UpdateAsset>,
}

/// Streaming download progress sample emitted during installer downloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct UpdateProgress {
    /// Number of bytes written to disk so far.
    pub downloaded_bytes: u64,
    /// Expected total bytes from HTTP `Content-Length` or release metadata, if known.
    pub total_bytes: Option<u64>,
}

/// Lifecycle stage of the in-app updater.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum UpdateStage {
    /// No check has completed yet in this session.
    #[default]
    Idle,
    /// Release check HTTP request is currently in flight.
    Checking,
    /// Running version is already equal to or newer than the latest release.
    UpToDate,
    /// A newer release is available and awaiting user action.
    Available,
    /// Currently downloading the matched Windows NSIS installer.
    Downloading {
        /// Bytes downloaded so far.
        downloaded_bytes: u64,
        /// Expected total bytes, if known.
        total_bytes: Option<u64>,
    },
    /// Download finished; verifying SHA-256 integrity.
    Verifying,
    /// Installer has been downloaded and verified and is ready to launch.
    ReadyToInstall {
        /// Local filesystem path to the verified NSIS installer `.exe`.
        installer_path: PathBuf,
    },
    /// Native NSIS installer has been launched and the application is handing off.
    Installing,
    /// Checking, downloading, verifying, or launching the update failed.
    Failed {
        /// Human-readable error detail.
        message: String,
    },
}

impl UpdateStage {
    /// Returns `true` while an installer is being downloaded, verified, waiting to be launched,
    /// or handed off to the installer, so background checks must not replace the stage.
    #[must_use]
    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::Downloading { .. }
                | Self::Verifying
                | Self::ReadyToInstall { .. }
                | Self::Installing
        )
    }

    /// Stable lowercase stage name used in logs and sanitized diagnostics.
    #[must_use]
    pub const fn stage_name(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Checking => "checking",
            Self::UpToDate => "up_to_date",
            Self::Available => "available",
            Self::Downloading { .. } => "downloading",
            Self::Verifying => "verifying",
            Self::ReadyToInstall { .. } => "ready_to_install",
            Self::Installing => "installing",
            Self::Failed { .. } => "failed",
        }
    }
}

/// Aggregate updater runtime state.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct UpdateRuntimeState {
    /// Current updater lifecycle stage.
    pub stage: UpdateStage,
    /// Most recent release check payload, if any check has succeeded.
    pub latest: Option<UpdateCheckResult>,
    /// Unix timestamp (seconds) of the last completed check attempt.
    pub last_checked_unix_secs: Option<i64>,
    /// `true` when the latest check was triggered automatically on startup rather than manually.
    pub triggered_automatically: bool,
}

impl UpdateRuntimeState {
    /// Returns the local verified installer path if the updater is in [`UpdateStage::ReadyToInstall`].
    #[must_use]
    pub fn ready_installer_path(&self) -> Option<&Path> {
        match &self.stage {
            UpdateStage::ReadyToInstall { installer_path } => Some(installer_path.as_path()),
            _ => None,
        }
    }
}

/// Callback invoked periodically while downloading an installer asset.
pub type UpdateDownloadProgressFn = Arc<dyn Fn(UpdateProgress) + Send + Sync>;

/// Pluggable release update checker abstraction.
pub trait UpdateChecker: Send + Sync + 'static {
    /// Checks whether a newer release is available compared to `current_version`.
    fn check_latest(&self, current_version: &str) -> Result<UpdateCheckResult, CoreError>;
}

/// Pluggable installer binary downloader & SHA-256 verifier.
pub trait UpdateDownloader: Send + Sync + 'static {
    /// Downloads and verifies `asset` into `dest_dir`, returning the verified local file path.
    fn download_installer(
        &self,
        asset: &UpdateAsset,
        dest_dir: &Path,
        cancel: Arc<AtomicBool>,
        on_progress: UpdateDownloadProgressFn,
    ) -> Result<PathBuf, CoreError>;
}

/// Pluggable native installer launcher (locked to Windows NSIS in production).
pub trait UpdateInstaller: Send + Sync + 'static {
    /// Launches the downloaded and verified installer at `installer_path`.
    fn launch_installer(&self, installer_path: &Path) -> Result<(), CoreError>;
}

/// Raw GitHub Release asset metadata deserialized from the Releases REST API.
#[derive(Debug, Clone, Deserialize)]
pub struct GitHubReleaseAsset {
    /// Release asset file name.
    pub name: String,
    /// Direct browser download URL.
    pub browser_download_url: String,
    /// File size in bytes.
    #[serde(default)]
    pub size: Option<u64>,
    /// Optional digest string returned by GitHub (for example `"sha256:..."`).
    #[serde(default)]
    pub digest: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubReleasePayload {
    tag_name: String,
    html_url: Option<String>,
    body: Option<String>,
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<GitHubReleaseAsset>,
}

fn ensure_rustls_provider() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        // Use ring explicitly so Windows builds do not require aws-lc-sys / cmake.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

fn build_http_agent(
    timeout: Duration,
    connect_timeout: Duration,
    use_env_proxy: bool,
) -> ureq::Agent {
    ensure_rustls_provider();
    let mut builder = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .timeout_connect(Some(connect_timeout))
        .timeout_recv_response(Some(UPDATE_DOWNLOAD_READ_TIMEOUT))
        .timeout_recv_body(Some(UPDATE_DOWNLOAD_READ_TIMEOUT))
        .http_status_as_error(false);
    if !use_env_proxy {
        builder = builder.proxy(None);
    }
    builder.build().into()
}

fn send_get_with_proxy_fallback(
    url: &str,
    user_agent: &str,
    timeout: Duration,
    extra_headers: &[(&str, &str)],
) -> Result<ureq::http::Response<ureq::Body>, CoreError> {
    let mut last_err: Option<String> = None;
    for use_env_proxy in [true, false] {
        let agent = build_http_agent(
            timeout,
            UPDATE_DOWNLOAD_CONNECT_TIMEOUT.min(timeout),
            use_env_proxy,
        );
        let mut req = agent.get(url).header("User-Agent", user_agent);
        for (k, v) in extra_headers {
            req = req.header(*k, *v);
        }
        match req.call() {
            Ok(resp) => return Ok(resp),
            Err(err) => {
                last_err = Some(err.to_string());
            }
        }
    }
    Err(CoreError::Update(
        last_err.unwrap_or_else(|| "HTTP request failed".into()),
    ))
}

/// Production [`UpdateChecker`] querying GitHub's `/releases/latest` REST API.
#[derive(Debug, Clone)]
pub struct GitHubUpdateChecker {
    api_url: String,
    fallback_page_url: String,
    timeout: Duration,
}

impl Default for GitHubUpdateChecker {
    fn default() -> Self {
        Self {
            api_url: DEFAULT_GITHUB_RELEASES_URL.to_owned(),
            fallback_page_url: DEFAULT_GITHUB_RELEASES_PAGE.to_owned(),
            timeout: UPDATE_CHECK_TIMEOUT,
        }
    }
}

impl GitHubUpdateChecker {
    /// Creates a [`GitHubUpdateChecker`] targeting a custom Releases API URL (useful for tests).
    pub fn with_api_url(api_url: impl Into<String>) -> Self {
        Self {
            api_url: api_url.into(),
            ..Self::default()
        }
    }
}

impl UpdateChecker for GitHubUpdateChecker {
    fn check_latest(&self, current_version: &str) -> Result<UpdateCheckResult, CoreError> {
        let current = strip_v_prefix(current_version).to_owned();
        let user_agent = format!("wt-wingman/{current}");

        let resp = send_get_with_proxy_fallback(
            &self.api_url,
            &user_agent,
            self.timeout,
            &[("Accept", "application/vnd.github+json")],
        )
        .map_err(|err| CoreError::Update(format!("update check request failed: {err}")))?;

        let status = resp.status().as_u16();
        // Repository with no formal GitHub Release yet returns 404: treat as up-to-date.
        if status == 404 {
            return Ok(UpdateCheckResult {
                current_version: current.clone(),
                latest_version: current,
                has_update: false,
                release_url: self.fallback_page_url.clone(),
                release_notes: None,
                published_at: None,
                installer_asset: None,
            });
        }
        if !(200..300).contains(&status) {
            return Err(CoreError::Update(format!(
                "update check returned HTTP {status}"
            )));
        }

        let bytes = resp
            .into_body()
            .with_config()
            .limit(MAX_UPDATE_BODY_BYTES)
            .read_to_vec()
            .map_err(|err| {
                CoreError::Update(format!("failed to read release response body: {err}"))
            })?;
        let payload: GitHubReleasePayload = serde_json::from_slice(&bytes).map_err(|err| {
            CoreError::Update(format!("failed to parse release response JSON: {err}"))
        })?;

        let latest = strip_v_prefix(&payload.tag_name).to_owned();
        let has_update = is_newer_semver(&current, &latest);
        let release_url = payload
            .html_url
            .filter(|u| !u.trim().is_empty())
            .unwrap_or_else(|| self.fallback_page_url.clone());
        let release_notes = payload.body.and_then(|body| {
            let trimmed = body.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            }
        });
        // Only non-portable Windows builds can run the NSIS `.exe` installer; portable copies
        // and non-Windows builds fall back to opening the release page.
        let installer_asset = if cfg!(windows) && !wingman_config::is_portable_install() {
            select_windows_nsis_asset(&payload.assets, std::env::consts::ARCH)
        } else {
            None
        };

        Ok(UpdateCheckResult {
            current_version: current,
            latest_version: latest,
            has_update,
            release_url,
            release_notes,
            published_at: payload.published_at,
            installer_asset,
        })
    }
}

/// Production [`UpdateDownloader`] streaming installer binaries over HTTPS (`rustls`) with
/// retries, HTTP `Range` resume, mandatory SHA-256 verification, and atomic `.part` -> final rename.
#[derive(Debug, Clone)]
pub struct HttpUpdateDownloader {
    max_retries: usize,
}

impl Default for HttpUpdateDownloader {
    fn default() -> Self {
        Self {
            max_retries: UPDATE_DOWNLOAD_MAX_RETRIES,
        }
    }
}

impl HttpUpdateDownloader {
    /// Creates a production [`HttpUpdateDownloader`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn resolve_expected_sha256(&self, asset: &UpdateAsset) -> Result<String, CoreError> {
        if let Some(ref digest) = asset.sha256
            && let Some(clean) = normalize_sha256_hex(digest)
        {
            return Ok(clean);
        }

        let Some(ref checksum_url) = asset.checksum_url else {
            return Err(CoreError::Update(format!(
                "release asset `{}` has no SHA-256 digest or checksum file; refusing to download an unverifiable installer",
                asset.name
            )));
        };
        validate_download_url(checksum_url)?;

        let resp = send_get_with_proxy_fallback(
            checksum_url,
            DEFAULT_UPDATE_USER_AGENT,
            UPDATE_CHECKSUM_TIMEOUT,
            &[],
        )
        .map_err(|err| CoreError::Update(format!("failed to download checksum manifest: {err}")))?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(CoreError::Update(format!(
                "checksum manifest request returned HTTP {status}"
            )));
        }
        let bytes = resp
            .into_body()
            .with_config()
            .limit(MAX_CHECKSUM_BODY_BYTES)
            .read_to_vec()
            .map_err(|err| CoreError::Update(format!("failed to read checksum manifest: {err}")))?;
        let text = String::from_utf8_lossy(&bytes);
        parse_sha256_manifest(&text, &asset.name).ok_or_else(|| {
            CoreError::Update(format!(
                "checksum manifest did not contain a valid SHA-256 entry for `{}`",
                asset.name
            ))
        })
    }
}

fn reset_part_file_and_hasher(
    file: &mut fs::File,
    hasher: &mut Sha256,
    downloaded: &mut u64,
) -> Result<(), CoreError> {
    file.set_len(0).map_err(|err| {
        CoreError::Update(format!("failed to reset staging installer file: {err}"))
    })?;
    file.seek(SeekFrom::Start(0)).map_err(|err| {
        CoreError::Update(format!("failed to rewind staging installer file: {err}"))
    })?;
    *hasher = Sha256::new();
    *downloaded = 0;
    Ok(())
}

fn parse_content_range(header: &str) -> Option<(u64, Option<u64>)> {
    let trimmed = header.trim();
    let rest = trimmed
        .strip_prefix("bytes ")
        .or_else(|| trimmed.strip_prefix("BYTES "))?
        .trim();
    let (range_part, total_part) = rest.split_once('/')?;
    let (start_str, _end_str) = range_part.split_once('-')?;
    let start = start_str.trim().parse::<u64>().ok()?;
    let total = match total_part.trim() {
        "*" => None,
        digits => Some(digits.parse::<u64>().ok()?),
    };
    Some((start, total))
}

impl UpdateDownloader for HttpUpdateDownloader {
    fn download_installer(
        &self,
        asset: &UpdateAsset,
        dest_dir: &Path,
        cancel: Arc<AtomicBool>,
        on_progress: UpdateDownloadProgressFn,
    ) -> Result<PathBuf, CoreError> {
        validate_download_url(&asset.download_url)?;
        let safe_name = sanitize_asset_file_name(&asset.name)?;
        fs::create_dir_all(dest_dir).map_err(|err| {
            CoreError::Update(format!(
                "failed to create update directory `{}`: {err}",
                dest_dir.display()
            ))
        })?;

        let expected_sha256 = self.resolve_expected_sha256(asset)?;
        if cancel.load(Ordering::Relaxed) {
            return Err(CoreError::Update("update download cancelled".into()));
        }

        let final_path = dest_dir.join(&safe_name);
        let part_seq = PART_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let part_path = dest_dir.join(format!(
            "{safe_name}.{}-{part_seq}.part",
            std::process::id()
        ));

        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&part_path)
            .map_err(|err| {
                CoreError::Update(format!(
                    "failed to create staging installer file `{}`: {err}",
                    part_path.display()
                ))
            })?;

        let mut hasher = Sha256::new();
        let mut downloaded: u64 = 0;
        let mut total_bytes: Option<u64> = asset.size_bytes;
        let mut last_emit = Instant::now();
        on_progress(UpdateProgress {
            downloaded_bytes: 0,
            total_bytes,
        });

        let stream_result: Result<(), CoreError> = (|| {
            let max_attempts = self.max_retries.saturating_add(1).max(2);
            let mut last_err: Option<CoreError> = None;

            for attempt in 0..max_attempts {
                if cancel.load(Ordering::Relaxed) {
                    return Err(CoreError::Update("update download cancelled".into()));
                }

                let use_env_proxy = attempt % 2 == 0;
                ensure_rustls_provider();
                let agent = ureq::Agent::config_builder()
                    .timeout_connect(Some(UPDATE_DOWNLOAD_CONNECT_TIMEOUT))
                    .timeout_recv_response(Some(UPDATE_DOWNLOAD_READ_TIMEOUT))
                    .timeout_recv_body(Some(UPDATE_DOWNLOAD_READ_TIMEOUT))
                    .http_status_as_error(false);
                let agent: ureq::Agent = if use_env_proxy {
                    agent.build().into()
                } else {
                    agent.proxy(None).build().into()
                };

                let mut req = agent
                    .get(&asset.download_url)
                    .header("User-Agent", DEFAULT_UPDATE_USER_AGENT);
                if downloaded > 0 {
                    req = req.header("Range", &format!("bytes={downloaded}-"));
                }

                let resp = match req.call() {
                    Ok(resp) => resp,
                    Err(err) => {
                        last_err = Some(CoreError::Update(format!(
                            "installer download request failed: {err}"
                        )));
                        continue;
                    }
                };

                let status = resp.status().as_u16();
                if status == 416 && downloaded > 0 {
                    reset_part_file_and_hasher(&mut file, &mut hasher, &mut downloaded)?;
                    on_progress(UpdateProgress {
                        downloaded_bytes: 0,
                        total_bytes,
                    });
                    last_err = Some(CoreError::Update(
                        "installer download returned HTTP 416".into(),
                    ));
                    continue;
                }
                if !(200..300).contains(&status) {
                    let core_err =
                        CoreError::Update(format!("installer download returned HTTP {status}"));
                    if status == 407 || status == 408 || status == 429 || status >= 500 {
                        last_err = Some(core_err);
                        continue;
                    }
                    return Err(core_err);
                }

                let expected_attempt_bytes = resp
                    .headers()
                    .get("content-length")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok());

                if status == 206 {
                    let parsed_range = resp
                        .headers()
                        .get("content-range")
                        .and_then(|v| v.to_str().ok())
                        .and_then(parse_content_range);
                    if downloaded == 0 {
                        if let Some((start, total)) = parsed_range {
                            if start != 0 {
                                last_err = Some(CoreError::Update(format!(
                                    "unexpected Content-Range start {start}"
                                )));
                                continue;
                            }
                            if let Some(t) = total {
                                total_bytes = Some(t);
                            }
                        } else if let Some(len) = expected_attempt_bytes {
                            total_bytes = Some(len);
                        }
                    } else if let Some((start, range_total)) = parsed_range {
                        if start == downloaded {
                            if let Some(t) = range_total {
                                total_bytes = Some(t);
                            }
                        } else if start == 0 {
                            reset_part_file_and_hasher(&mut file, &mut hasher, &mut downloaded)?;
                            if let Some(t) = range_total.or(expected_attempt_bytes) {
                                total_bytes = Some(t);
                            }
                        } else {
                            reset_part_file_and_hasher(&mut file, &mut hasher, &mut downloaded)?;
                            last_err = Some(CoreError::Update(format!(
                                "mismatched Content-Range start {start}"
                            )));
                            continue;
                        }
                    }
                } else {
                    if downloaded > 0 {
                        reset_part_file_and_hasher(&mut file, &mut hasher, &mut downloaded)?;
                        on_progress(UpdateProgress {
                            downloaded_bytes: 0,
                            total_bytes,
                        });
                    }
                    total_bytes = expected_attempt_bytes.or(asset.size_bytes);
                }

                if let Some(total) = total_bytes
                    && total > MAX_INSTALLER_DOWNLOAD_BYTES
                {
                    return Err(CoreError::Update(format!(
                        "installer size {total} bytes exceeds safety limit of {MAX_INSTALLER_DOWNLOAD_BYTES} bytes"
                    )));
                }

                let mut reader = resp.into_body().into_reader();
                let mut buf = [0u8; 64 * 1024];
                let mut attempt_bytes_read: u64 = 0;
                let mut stream_err: Option<CoreError> = None;

                loop {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(CoreError::Update("update download cancelled".into()));
                    }
                    match reader.read(&mut buf) {
                        Ok(0) => {
                            if let Some(expected_len) = expected_attempt_bytes
                                && attempt_bytes_read < expected_len
                            {
                                stream_err = Some(CoreError::Update(format!(
                                    "installer stream ended prematurely ({attempt_bytes_read}/{expected_len} bytes)"
                                )));
                            }
                            break;
                        }
                        Ok(n) => {
                            let chunk = &buf[..n];
                            downloaded = downloaded.saturating_add(n as u64);
                            attempt_bytes_read = attempt_bytes_read.saturating_add(n as u64);
                            if downloaded > MAX_INSTALLER_DOWNLOAD_BYTES {
                                return Err(CoreError::Update(format!(
                                    "installer download exceeded safety limit of {MAX_INSTALLER_DOWNLOAD_BYTES} bytes"
                                )));
                            }
                            file.write_all(chunk).map_err(|err| {
                                CoreError::Update(format!("failed to write installer chunk: {err}"))
                            })?;
                            hasher.update(chunk);

                            if last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL {
                                last_emit = Instant::now();
                                on_progress(UpdateProgress {
                                    downloaded_bytes: downloaded,
                                    total_bytes,
                                });
                            }
                        }
                        Err(err) => {
                            stream_err = Some(CoreError::Update(format!(
                                "installer stream read failed: {err}"
                            )));
                            break;
                        }
                    }
                }

                if let Some(err) = stream_err {
                    let _ = file.flush();
                    last_err = Some(err);
                    continue;
                }

                file.flush().map_err(|err| {
                    CoreError::Update(format!("failed to flush installer file: {err}"))
                })?;
                file.sync_all().map_err(|err| {
                    CoreError::Update(format!("failed to sync installer file: {err}"))
                })?;
                return Ok(());
            }

            Err(last_err.unwrap_or_else(|| {
                CoreError::Update("installer download failed across retries".into())
            }))
        })();

        drop(file);
        if let Err(err) = stream_result {
            let _ = fs::remove_file(&part_path);
            return Err(err);
        }

        on_progress(UpdateProgress {
            downloaded_bytes: downloaded,
            total_bytes: total_bytes.or(Some(downloaded)),
        });

        let actual = format_sha256_hex(&hasher.finalize());
        if !actual.eq_ignore_ascii_case(&expected_sha256) {
            let _ = fs::remove_file(&part_path);
            return Err(CoreError::Update(format!(
                "installer SHA-256 mismatch: expected {expected_sha256}, got {actual}"
            )));
        }

        if cancel.load(Ordering::Relaxed) {
            let _ = fs::remove_file(&part_path);
            return Err(CoreError::Update("update download cancelled".into()));
        }

        if final_path.exists() {
            let _ = fs::remove_file(&final_path);
        }
        fs::rename(&part_path, &final_path).map_err(|err| {
            CoreError::Update(format!(
                "failed to finalize downloaded installer `{}`: {err}",
                final_path.display()
            ))
        })?;

        Ok(final_path)
    }
}

/// Production [`UpdateInstaller`] invoking the downloaded Windows NSIS setup executable
/// silently (`/S`) with `/WT_WINGMAN_LAUNCH=1` via [`wingman_sys::launch_installer`], so the
/// installer upgrades in place and relaunches WT-Wingman as the signed-in user.
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsNsisInstaller;

impl UpdateInstaller for WindowsNsisInstaller {
    fn launch_installer(&self, installer_path: &Path) -> Result<(), CoreError> {
        if wingman_config::is_portable_install() {
            return Err(CoreError::Update(
                "portable copies are updated by downloading the new portable archive; refusing to run the installer"
                    .into(),
            ));
        }
        if !installer_path.is_file() {
            return Err(CoreError::Update(format!(
                "downloaded installer not found at `{}`",
                installer_path.display()
            )));
        }
        #[cfg(windows)]
        {
            let is_exe = installer_path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
            if !is_exe {
                return Err(CoreError::Update(format!(
                    "refusing to launch non-NSIS installer file `{}`",
                    installer_path.display()
                )));
            }
        }
        wingman_sys::launch_installer(installer_path, &["/S", "/WT_WINGMAN_LAUNCH=1"])
            .map_err(|err| CoreError::Update(format!("failed to launch NSIS installer: {err}")))
    }
}

/// Deterministic [`UpdateChecker`] returning a static result (for tests).
#[derive(Debug, Clone)]
pub struct StaticUpdateChecker {
    result: UpdateCheckResult,
}

impl StaticUpdateChecker {
    /// Creates a [`StaticUpdateChecker`] that always yields `result`.
    #[must_use]
    pub fn new(result: UpdateCheckResult) -> Self {
        Self { result }
    }
}

impl UpdateChecker for StaticUpdateChecker {
    fn check_latest(&self, _current_version: &str) -> Result<UpdateCheckResult, CoreError> {
        Ok(self.result.clone())
    }
}

/// Deterministic [`UpdateInstaller`] recording launched installer paths without executing binaries.
#[derive(Debug, Default)]
pub struct RecordingUpdateInstaller {
    launched: Mutex<Vec<PathBuf>>,
}

impl RecordingUpdateInstaller {
    /// Returns all installer paths passed to [`Self::launch_installer`].
    #[must_use]
    pub fn launched_paths(&self) -> Vec<PathBuf> {
        self.launched
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

impl UpdateInstaller for RecordingUpdateInstaller {
    fn launch_installer(&self, installer_path: &Path) -> Result<(), CoreError> {
        if !installer_path.is_file() {
            return Err(CoreError::Update(format!(
                "installer does not exist: {}",
                installer_path.display()
            )));
        }
        self.launched
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(installer_path.to_path_buf());
        Ok(())
    }
}

/// Strips a leading `v` or `V` and surrounding whitespace from a version string.
#[must_use]
pub fn strip_v_prefix(raw: &str) -> &str {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed)
}

/// Normalizes a version tag for equality comparison (trimmed, lowercase, no leading `v`).
#[must_use]
pub fn normalize_version_tag(raw: &str) -> String {
    strip_v_prefix(raw).to_ascii_lowercase()
}

/// Returns `true` when `candidate` is strictly newer than `current` under SemVer comparison.
#[must_use]
pub fn is_newer_semver(current: &str, candidate: &str) -> bool {
    let Some(cur) = parse_semver(current) else {
        return false;
    };
    let Some(cand) = parse_semver(candidate) else {
        return false;
    };
    cand > cur
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedSemver {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Option<Vec<PreIdent>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PreIdent {
    Numeric(u64),
    Alpha(String),
}

impl Ord for PreIdent {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        match (self, other) {
            (Self::Numeric(a), Self::Numeric(b)) => a.cmp(b),
            (Self::Numeric(_), Self::Alpha(_)) => std::cmp::Ordering::Less,
            (Self::Alpha(_), Self::Numeric(_)) => std::cmp::Ordering::Greater,
            (Self::Alpha(a), Self::Alpha(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreIdent {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ParsedSemver {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.prerelease, &other.prerelease) {
                (None, None) => std::cmp::Ordering::Equal,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (Some(_), None) => std::cmp::Ordering::Less,
                (Some(a), Some(b)) => a.cmp(b),
            })
    }
}

impl PartialOrd for ParsedSemver {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

fn parse_semver(raw: &str) -> Option<ParsedSemver> {
    let clean = strip_v_prefix(raw);
    let without_build = clean.split('+').next()?;
    let (core, pre) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let prerelease = pre.map(|p| {
        p.split('.')
            .map(|ident| match ident.parse::<u64>() {
                Ok(n) => PreIdent::Numeric(n),
                Err(_) => PreIdent::Alpha(ident.to_owned()),
            })
            .collect()
    });
    Some(ParsedSemver {
        major,
        minor,
        patch,
        prerelease,
    })
}

/// Selects the best matching Windows NSIS setup `.exe` asset for `target_arch` (`x86_64` or `aarch64`)
/// and attaches any sibling `.sha256` / `SHA256SUMS.txt` checksum URL.
///
/// Only `.exe` assets qualify, so `WT-Wingman-<version>-windows-<arch>-portable.zip` is never
/// selected as an in-app NSIS installer.
#[must_use]
pub fn select_windows_nsis_asset(
    assets: &[GitHubReleaseAsset],
    target_arch: &str,
) -> Option<UpdateAsset> {
    let arch_tokens: &[&str] = match target_arch.trim().to_ascii_lowercase().as_str() {
        "aarch64" | "arm64" => &["arm64", "aarch64"],
        _ => &["x64", "amd64", "x86_64"],
    };

    let mut best: Option<(u8, &GitHubReleaseAsset)> = None;
    for asset in assets {
        let lower = asset.name.to_ascii_lowercase();
        if !lower.ends_with(".exe") || asset.browser_download_url.trim().is_empty() {
            continue;
        }
        let is_setup =
            lower.contains("setup") || lower.contains("nsis") || lower.contains("installer");
        let is_win = lower.contains("win");
        let matches_arch = arch_tokens.iter().any(|tok| lower.contains(tok));
        let matches_other_arch = if arch_tokens[0] == "arm64" {
            ["x64", "amd64", "x86_64"]
                .iter()
                .any(|tok| lower.contains(tok))
        } else {
            ["arm64", "aarch64"].iter().any(|tok| lower.contains(tok))
        };
        if matches_other_arch {
            continue;
        }

        let score = match (is_win, matches_arch, is_setup) {
            (true, true, true) => 4,
            (false, true, true) => 3,
            (true, false, true) if arch_tokens[0] == "x64" => 2,
            (true, true, false) => 1,
            _ => 0,
        };
        if score == 0 {
            continue;
        }
        if best.is_none_or(|(best_score, _)| score > best_score) {
            best = Some((score, asset));
        }
    }

    let (_, chosen) = best?;
    let sha256 = chosen.digest.as_deref().and_then(normalize_sha256_hex);

    let exact_sha_name = format!("{}.sha256", chosen.name).to_ascii_lowercase();
    let checksum_url = assets
        .iter()
        .find(|a| a.name.to_ascii_lowercase() == exact_sha_name)
        .or_else(|| {
            assets.iter().find(|a| {
                let lower = a.name.to_ascii_lowercase();
                lower == "sha256sums.txt" || lower == "sha256sums"
            })
        })
        .map(|a| a.browser_download_url.clone())
        .filter(|u| !u.trim().is_empty());

    Some(UpdateAsset {
        name: chosen.name.clone(),
        download_url: chosen.browser_download_url.clone(),
        size_bytes: chosen.size,
        sha256,
        checksum_url,
    })
}

/// Normalizes a SHA-256 hex string (optionally prefixed with `"sha256:"`), returning `None` if invalid.
#[must_use]
pub fn normalize_sha256_hex(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .strip_prefix("sha256:")
        .or_else(|| raw.trim().strip_prefix("SHA256:"))
        .unwrap_or(raw.trim());
    if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(trimmed.to_ascii_lowercase())
    } else {
        None
    }
}

/// Parses a `.sha256` or `SHA256SUMS.txt` manifest and extracts the SHA-256 digest matching `asset_name`.
#[must_use]
pub fn parse_sha256_manifest(manifest: &str, asset_name: &str) -> Option<String> {
    let target = asset_name.trim().to_ascii_lowercase();
    let mut single_bare_hash: Option<String> = None;
    let mut non_empty_lines = 0usize;

    for raw_line in manifest.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        non_empty_lines += 1;

        if let Some(hash) = normalize_sha256_hex(line) {
            single_bare_hash = Some(hash);
            continue;
        }

        let mut parts = line.split_whitespace();
        let Some(first) = parts.next() else {
            continue;
        };
        if let Some(hash) = normalize_sha256_hex(first) {
            let rest = line[first.len()..].trim().trim_start_matches('*');
            let file_name = rest
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(rest)
                .to_ascii_lowercase();
            if file_name == target {
                return Some(hash);
            }
        }
    }

    if non_empty_lines == 1 {
        single_bare_hash
    } else {
        None
    }
}

/// Sanitizes an upstream asset filename to prevent path traversal.
pub fn sanitize_asset_file_name(name: &str) -> Result<String, CoreError> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.chars().any(char::is_control)
    {
        return Err(CoreError::Update(format!(
            "unsafe release asset filename `{name}`"
        )));
    }
    Ok(trimmed.to_owned())
}

/// Validates that an update download URL uses `https://` (or `http://127.0.0.1` / `http://localhost` for local tests).
pub fn validate_download_url(url: &str) -> Result<(), CoreError> {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    let allowed = lower.starts_with("https://")
        || lower.starts_with("http://127.0.0.1:")
        || lower.starts_with("http://localhost:");
    if !allowed || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(CoreError::Update(format!(
            "refusing insecure or malformed update URL `{trimmed}`"
        )));
    }
    Ok(())
}

fn format_sha256_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_v_prefix_and_prereleases() {
        assert!(is_newer_semver("0.1.0", "0.1.1"));
        assert!(is_newer_semver("0.1.0", "v0.2.0"));
        assert!(is_newer_semver("0.1.0-rc.1", "0.1.0"));
        assert!(is_newer_semver("0.1.0-rc.1", "0.1.0-rc.2"));
        assert!(!is_newer_semver("0.1.0", "0.1.0"));
        assert!(!is_newer_semver("0.2.0", "0.1.9"));
        assert!(!is_newer_semver("0.1.0", "0.1.0-rc.1"));
    }

    #[test]
    fn select_windows_nsis_asset_picks_matching_exe_and_checksum_ignoring_portable_zip() {
        let assets = vec![
            GitHubReleaseAsset {
                name: "WT-Wingman-0.2.0-windows-x64-portable.zip".into(),
                browser_download_url: "https://example.com/portable.zip".into(),
                size: Some(10_000_000),
                digest: None,
            },
            GitHubReleaseAsset {
                name: "WT-Wingman-0.2.0-windows-x64-setup.exe".into(),
                browser_download_url: "https://example.com/setup.exe".into(),
                size: Some(12_000_000),
                digest: Some(format!("sha256:{}", "a".repeat(64))),
            },
            GitHubReleaseAsset {
                name: "WT-Wingman-0.2.0-windows-x64-setup.exe.sha256".into(),
                browser_download_url: "https://example.com/setup.exe.sha256".into(),
                size: Some(128),
                digest: None,
            },
            GitHubReleaseAsset {
                name: "WT-Wingman-0.2.0-windows-arm64-setup.exe".into(),
                browser_download_url: "https://example.com/arm64-setup.exe".into(),
                size: Some(11_000_000),
                digest: None,
            },
        ];

        let picked = select_windows_nsis_asset(&assets, "x86_64").expect("x64 asset");
        assert_eq!(picked.name, "WT-Wingman-0.2.0-windows-x64-setup.exe");
        assert_eq!(picked.sha256.as_deref(), Some("a".repeat(64).as_str()));
        assert_eq!(
            picked.checksum_url.as_deref(),
            Some("https://example.com/setup.exe.sha256")
        );

        let picked_arm = select_windows_nsis_asset(&assets, "aarch64").expect("arm64 asset");
        assert_eq!(picked_arm.name, "WT-Wingman-0.2.0-windows-arm64-setup.exe");
    }

    #[test]
    fn parse_sha256_manifest_handles_sha256sums_and_single_line() {
        let h1 = "1".repeat(64);
        let h2 = "2".repeat(64);
        let sums = format!(
            "{h1}  WT-Wingman-0.2.0-windows-x64-setup.exe\n{h2}  WT-Wingman-0.2.0-windows-x64-portable.zip\n"
        );
        assert_eq!(
            parse_sha256_manifest(&sums, "WT-Wingman-0.2.0-windows-x64-setup.exe").as_deref(),
            Some(h1.as_str())
        );
        assert_eq!(
            parse_sha256_manifest(&h2, "WT-Wingman-0.2.0-windows-x64-setup.exe").as_deref(),
            Some(h2.as_str())
        );
        assert_eq!(parse_sha256_manifest(&sums, "missing.exe"), None);
    }

    #[test]
    fn sanitize_and_validate_reject_unsafe_inputs() {
        assert!(sanitize_asset_file_name("../evil.exe").is_err());
        assert!(sanitize_asset_file_name("dir/evil.exe").is_err());
        assert!(sanitize_asset_file_name("WT-Wingman-0.2.0-windows-x64-setup.exe").is_ok());

        assert!(
            validate_download_url(
                "https://github.com/wangdiandao/WT-Wingman/releases/download/v0.2.0/setup.exe"
            )
            .is_ok()
        );
        assert!(validate_download_url("http://example.com/setup.exe").is_err());
        assert!(validate_download_url("file:///C:/setup.exe").is_err());
    }
}
