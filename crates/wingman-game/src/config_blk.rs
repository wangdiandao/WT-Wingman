use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use wingman_blk::{
    ConfigSwitches, decode_blk_bytes, patch_config_blk, patch_hangar_blk, read_config_switches,
};
use wingman_sys::{ProcessChecker, SystemProcessChecker, atomic_write, is_read_only};

use crate::error::GameError;

/// Backup filename created next to `config.blk` prior to any modification.
pub const CONFIG_BACKUP_FILENAME: &str = "config.blk.wt-wingman.bak";

/// Current state of `<WT_ROOT>/config.blk`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigBlkStatus {
    /// Path to `<WT_ROOT>/config.blk`.
    pub path: PathBuf,
    /// Path to `<WT_ROOT>/config.blk.wt-wingman.bak`.
    pub backup_path: PathBuf,
    /// Whether `config.blk` exists on disk.
    pub exists: bool,
    /// Whether `config.blk` has the read-only attribute set.
    pub is_read_only: bool,
    /// Whether `config.blk.wt-wingman.bak` exists.
    pub has_backup: bool,
    /// Currently parsed War Thunder mod switches.
    pub switches: ConfigSwitches,
    /// Top-level `hangarBlk:t="..."` value if configured.
    #[serde(default)]
    pub hangar_blk: Option<String>,
}

/// Requested changes to apply to `<WT_ROOT>/config.blk`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigPatchRequest {
    /// Set `sound { enable_mod:b=yes/no }` when `Some`.
    pub enable_sound_mod: Option<bool>,
    /// Set `debug { testLocalization:b=yes/no }` when `Some`.
    pub test_localization: Option<bool>,
    /// When `Some(Some(val))`, sets/updates root `hangarBlk:t="<val>"`.
    /// When `Some(None)`, removes any root `hangarBlk` line cleanly.
    /// When `None`, leaves `hangarBlk` untouched.
    #[serde(default)]
    pub hangar_blk: Option<Option<String>>,
}

/// Outcome returned after applying a [`ConfigPatchRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigPatchOutcome {
    /// `true` if `config.blk` contents actually changed and were rewritten.
    pub changed: bool,
    /// `true` if `config.blk.wt-wingman.bak` was written prior to patching.
    pub backup_created: bool,
    /// Path to the backup file.
    pub backup_path: PathBuf,
    /// Resulting switches after patching.
    pub switches: ConfigSwitches,
}

/// Safe `config.blk` reader and patcher enforcing game-process checks, read-only refusal,
/// pre-write backups, and atomic file replacement.
#[derive(Debug, Clone)]
pub struct ConfigBlkManager<P: ProcessChecker = SystemProcessChecker> {
    game_root: PathBuf,
    process_checker: P,
}

impl ConfigBlkManager<SystemProcessChecker> {
    /// Creates a [`ConfigBlkManager`] using the live OS [`SystemProcessChecker`].
    #[must_use]
    pub fn new(game_root: impl Into<PathBuf>) -> Self {
        Self {
            game_root: game_root.into(),
            process_checker: SystemProcessChecker,
        }
    }
}

impl<P: ProcessChecker> ConfigBlkManager<P> {
    /// Creates a [`ConfigBlkManager`] with an injected [`ProcessChecker`] (for headless testing).
    #[must_use]
    pub fn with_process_checker(game_root: impl Into<PathBuf>, process_checker: P) -> Self {
        Self {
            game_root: game_root.into(),
            process_checker,
        }
    }

    /// Returns `<WT_ROOT>/config.blk`.
    #[must_use]
    pub fn config_path(&self) -> PathBuf {
        self.game_root.join("config.blk")
    }

    /// Returns `<WT_ROOT>/config.blk.wt-wingman.bak`.
    #[must_use]
    pub fn backup_path(&self) -> PathBuf {
        self.game_root.join(CONFIG_BACKUP_FILENAME)
    }

    /// Inspects `config.blk` without modifying any files.
    pub fn inspect(&self) -> Result<ConfigBlkStatus, GameError> {
        let path = self.config_path();
        let backup_path = self.backup_path();
        let has_backup = backup_path.is_file();

        if !path.is_file() {
            return Ok(ConfigBlkStatus {
                path,
                backup_path,
                exists: false,
                is_read_only: false,
                has_backup,
                switches: ConfigSwitches::default(),
                hangar_blk: None,
            });
        }

        let ro = is_read_only(&path)?;
        let raw = fs::read(&path).map_err(|e| GameError::io(&path, e))?;
        let decoded = decode_blk_bytes(&raw)?;
        let switches = read_config_switches(&decoded.text)?;
        let hangar_blk = switches.hangar_blk.clone();

        Ok(ConfigBlkStatus {
            path,
            backup_path,
            exists: true,
            is_read_only: ro,
            has_backup,
            switches,
            hangar_blk,
        })
    }

    /// Safely patches `config.blk`:
    /// 1. Refuses if any War Thunder process (`aces.exe`, `aces-min-cpu.exe`, `aces-be.exe`) is running.
    /// 2. Refuses if `config.blk` is missing or marked read-only (never silently clears read-only).
    /// 3. Computes a lossless patch preserving all unrelated blocks, comments, and formatting.
    /// 4. If changes are needed, atomically writes `config.blk.wt-wingman.bak` first, then
    ///    atomically writes the updated `config.blk`.
    pub fn apply_patch(&self, req: &ConfigPatchRequest) -> Result<ConfigPatchOutcome, GameError> {
        self.ensure_game_not_running()?;

        let config_path = self.config_path();
        let backup_path = self.backup_path();
        if !config_path.is_file() {
            return Err(GameError::ConfigNotFound(config_path));
        }
        if is_read_only(&config_path)? {
            return Err(GameError::ConfigReadOnly(config_path));
        }

        let original_bytes = fs::read(&config_path).map_err(|e| GameError::io(&config_path, e))?;
        let decoded = decode_blk_bytes(&original_bytes)?;
        let mut patched_text =
            patch_config_blk(&decoded.text, req.enable_sound_mod, req.test_localization)?;
        if let Some(hangar_opt) = &req.hangar_blk {
            patched_text = patch_hangar_blk(&patched_text, hangar_opt.as_deref())?;
        }
        let switches = read_config_switches(&patched_text)?;

        if patched_text == decoded.text {
            return Ok(ConfigPatchOutcome {
                changed: false,
                backup_created: false,
                backup_path,
                switches,
            });
        }

        // Write backup atomically before modifying config.blk.
        atomic_write(&backup_path, &original_bytes).map_err(|source| GameError::BackupFailed {
            path: backup_path.clone(),
            source,
        })?;

        let mut output_bytes = Vec::with_capacity(patched_text.len() + 3);
        if decoded.encoding == wingman_blk::TextEncoding::Utf8Bom {
            output_bytes.extend_from_slice(b"\xEF\xBB\xBF");
        }
        output_bytes.extend_from_slice(patched_text.as_bytes());

        atomic_write(&config_path, &output_bytes)?;

        Ok(ConfigPatchOutcome {
            changed: true,
            backup_created: true,
            backup_path,
            switches,
        })
    }

    /// Convenience helper to toggle `sound { enable_mod:b=yes/no }`.
    pub fn set_sound_mod_enabled(&self, enabled: bool) -> Result<ConfigPatchOutcome, GameError> {
        self.apply_patch(&ConfigPatchRequest {
            enable_sound_mod: Some(enabled),
            test_localization: None,
            hangar_blk: None,
        })
    }

    /// Convenience helper to toggle `debug { testLocalization:b=yes/no }`.
    pub fn set_test_localization_enabled(
        &self,
        enabled: bool,
    ) -> Result<ConfigPatchOutcome, GameError> {
        self.apply_patch(&ConfigPatchRequest {
            enable_sound_mod: None,
            test_localization: Some(enabled),
            hangar_blk: None,
        })
    }

    /// Convenience helper to set, update, or remove root `hangarBlk:t="..."`.
    pub fn set_hangar_blk(
        &self,
        hangar_blk: Option<&str>,
    ) -> Result<ConfigPatchOutcome, GameError> {
        self.apply_patch(&ConfigPatchRequest {
            enable_sound_mod: None,
            test_localization: None,
            hangar_blk: Some(hangar_blk.map(str::to_owned)),
        })
    }

    /// Restores `config.blk` atomically from `config.blk.wt-wingman.bak` after checking that
    /// War Thunder is not running and `config.blk` is not read-only.
    pub fn restore_from_backup(&self) -> Result<(), GameError> {
        self.ensure_game_not_running()?;

        let config_path = self.config_path();
        let backup_path = self.backup_path();
        if !backup_path.is_file() {
            return Err(GameError::BackupNotFound(backup_path));
        }
        if config_path.is_file() && is_read_only(&config_path)? {
            return Err(GameError::ConfigReadOnly(config_path));
        }

        let backup_bytes = fs::read(&backup_path).map_err(|e| GameError::io(&backup_path, e))?;
        atomic_write(&config_path, &backup_bytes)?;
        Ok(())
    }

    /// Returns the managed game root path.
    #[must_use]
    pub fn game_root(&self) -> &Path {
        &self.game_root
    }

    fn ensure_game_not_running(&self) -> Result<(), GameError> {
        let running = self.process_checker.running_war_thunder_processes();
        if !running.is_empty() {
            let processes = running.into_iter().map(|p| p.name).collect();
            return Err(GameError::GameRunning { processes });
        }
        Ok(())
    }
}
