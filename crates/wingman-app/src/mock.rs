//! Minimal War Thunder mock dataset matching real file-derivable metadata.

use std::collections::BTreeMap;

use crate::i18n::AppLocale;

/// Top-level sidebar navigation destinations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SidebarRoute {
    /// Home overview dashboard.
    #[default]
    Home,
    /// Unified mod management workspace (Skins / Sounds / Sights / Localization).
    Manage,
    /// Application settings (Language only).
    Settings,
}

impl SidebarRoute {
    /// Stable string identifier for navigation widgets.
    pub const fn as_id(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Manage => "manage",
            Self::Settings => "settings",
        }
    }
}

/// Top category switcher inside the Manage page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ManageCategory {
    /// `UserSkins/` vehicle camouflages.
    #[default]
    Skins,
    /// `sound/mod/` voice and SFX `.bank` packs.
    Sounds,
    /// `UserSights/` custom gun sights.
    Sights,
    /// `lang/` declarative custom localization overlays.
    Localization,
}

impl ManageCategory {
    /// Stable category identifier.
    pub const fn as_id(self) -> &'static str {
        match self {
            Self::Skins => "skins",
            Self::Sounds => "sounds",
            Self::Sights => "sights",
            Self::Localization => "localization",
        }
    }

    /// Parses a [`ManageCategory`] from its stable string ID.
    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "skins" => Some(Self::Skins),
            "sounds" => Some(Self::Sounds),
            "sights" => Some(Self::Sights),
            "localization" => Some(Self::Localization),
            _ => None,
        }
    }
}

/// Quick status filter inside the Manage page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum StatusFilter {
    /// Show all items.
    #[default]
    All,
    /// Show only enabled items.
    Enabled,
    /// Show only disabled items.
    Disabled,
}

impl StatusFilter {
    /// Returns whether an item with `enabled` matches this filter.
    pub const fn matches(self, enabled: bool) -> bool {
        match self {
            Self::All => true,
            Self::Enabled => enabled,
            Self::Disabled => !enabled,
        }
    }
}

/// Mock preset loadout on the Home page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MockLoadout {
    /// Historical setup.
    #[default]
    Historical,
    /// Voice pack combo setup.
    VoiceCombo,
}

/// Bilingual text pair for realistic mock items across Chinese & English UI.
#[derive(Debug, Clone, Copy)]
pub struct BiText {
    /// Simplified Chinese text.
    pub zh: &'static str,
    /// English text.
    pub en: &'static str,
}

impl BiText {
    /// Resolves text for `locale`.
    pub const fn get(self, locale: AppLocale) -> &'static str {
        locale.pick(self.zh, self.en)
    }
}

/// Mock User Skin item (`UserSkins/`): only name, vehicle ID, size, and switch.
#[derive(Debug, Clone)]
pub struct MockSkin {
    /// Stable ID.
    pub id: &'static str,
    /// Display title.
    pub title: BiText,
    /// Target War Thunder vehicle ID from `.blk`.
    pub vehicle_id: &'static str,
    /// Disk size in MiB.
    pub size_mb: u32,
    /// Enabled state.
    pub enabled: bool,
}

/// Mock Sound Mod / Voice Pack item (`sound/mod/`).
#[derive(Debug, Clone)]
pub struct MockSoundMod {
    /// Stable ID.
    pub id: &'static str,
    /// Display title.
    pub title: BiText,
    /// Author / source label.
    pub author: &'static str,
    /// `.bank` filenames supplied by this pack.
    pub banks: &'static [&'static str],
    /// Disk size in MiB.
    pub size_mb: u32,
    /// Last verified War Thunder version (rendered as version number only, color-coded).
    pub verified_version: &'static str,
    /// Whether verified on the current game patch (controls badge color).
    pub version_current: bool,
    /// Enabled state.
    pub enabled: bool,
}

/// Mock Custom Gun Sight item (`UserSights/`): only fields derivable from `.blk` / path.
#[derive(Debug, Clone)]
pub struct MockSight {
    /// Stable ID.
    pub id: &'static str,
    /// Display title.
    pub title: BiText,
    /// Target vehicle ID or `all_tanks`.
    pub target_scope: &'static str,
    /// Whether bound universally to `all_tanks`.
    pub is_universal: bool,
    /// `.blk` filename.
    pub blk_file: &'static str,
    /// Enabled state.
    pub enabled: bool,
}

/// Mock Custom Localization Overlay item (`lang/`).
#[derive(Debug, Clone)]
pub struct MockLocOverlay {
    /// Stable ID.
    pub id: &'static str,
    /// Display title.
    pub title: BiText,
    /// Affected War Thunder `.csv` files.
    pub target_csvs: &'static [&'static str],
    /// Number of overridden string entries.
    pub entry_count: u32,
    /// Base game version this overlay was compiled against (color-coded).
    pub base_version: &'static str,
    /// Whether compiled against the current `lang/` base (controls badge color).
    pub base_synced: bool,
    /// Enabled state.
    pub enabled: bool,
}

/// Root in-memory mock store for the UI prototype.
#[derive(Debug, Clone)]
pub struct MockStore {
    /// Active UI locale.
    pub locale: AppLocale,
    /// War Thunder mock install path.
    pub game_path: &'static str,
    /// War Thunder mock version.
    pub game_version: &'static str,
    /// Whether Vanilla Mode is active.
    pub vanilla_mode: bool,
    /// Active preset loadout.
    pub loadout: MockLoadout,
    /// User skins.
    pub skins: Vec<MockSkin>,
    /// Priority-ordered sound packs (index 0 = highest priority).
    pub sounds: Vec<MockSoundMod>,
    /// Custom gun sights.
    pub sights: Vec<MockSight>,
    /// Declarative localization overlays.
    pub localizations: Vec<MockLocOverlay>,
}

impl Default for MockStore {
    fn default() -> Self {
        Self::seeded()
    }
}

impl MockStore {
    /// Creates the pre-populated War Thunder mock catalog.
    pub fn seeded() -> Self {
        Self {
            locale: AppLocale::ZhCn,
            game_path: r"E:\SteamLibrary\steamapps\common\War Thunder",
            game_version: "2.43.0.48",
            vanilla_mode: false,
            loadout: MockLoadout::Historical,
            skins: vec![
                MockSkin {
                    id: "skin-leo2a7v",
                    title: BiText {
                        zh: "Leopard 2A7V · 联邦国防军冬季迷彩",
                        en: "Leopard 2A7V · Bundeswehr Winter Camo",
                    },
                    vehicle_id: "germ_leopard_2a7v",
                    size_mb: 486,
                    enabled: true,
                },
                MockSkin {
                    id: "skin-su27sm",
                    title: BiText {
                        zh: "Su-27SM · 俄罗斯勇士飞行表演队",
                        en: "Su-27SM · Russian Knights Aerobatic",
                    },
                    vehicle_id: "su_27sm",
                    size_mb: 318,
                    enabled: true,
                },
                MockSkin {
                    id: "skin-ztz99a",
                    title: BiText {
                        zh: "ZTZ99A · 阅兵丛林数码迷彩",
                        en: "ZTZ99A · Parade Digital Woodland",
                    },
                    vehicle_id: "cn_ztz_99a",
                    size_mb: 294,
                    enabled: true,
                },
                MockSkin {
                    id: "skin-m1a2sep2",
                    title: BiText {
                        zh: "M1A2 SEP V2 · 沙漠行动风化涂装",
                        en: "M1A2 SEP V2 · Desert Weathered",
                    },
                    vehicle_id: "us_m1a2_sep2",
                    size_mb: 356,
                    enabled: false,
                },
                MockSkin {
                    id: "skin-f16c",
                    title: BiText {
                        zh: "F-16C · 蓝天使特别涂装",
                        en: "F-16C · Blue Angels Special",
                    },
                    vehicle_id: "f_16c_block_50",
                    size_mb: 242,
                    enabled: false,
                },
            ],
            sounds: vec![
                MockSoundMod {
                    id: "snd-rcsm",
                    title: BiText {
                        zh: "RCSM 拟真武器炮声与引擎音效",
                        en: "RCSM Realistic Weapons & Engines",
                    },
                    author: "RCSM Team",
                    banks: &[
                        "tanks_weapons.bank",
                        "tanks_engines.bank",
                        "aircraft_guns.bank",
                        "tanks_explosions.bank",
                    ],
                    size_mb: 412,
                    verified_version: "2.43",
                    version_current: true,
                    enabled: true,
                },
                MockSoundMod {
                    id: "snd-crew-ba",
                    title: BiText {
                        zh: "碧蓝档案 · 车组语音包",
                        en: "Blue Archive · Ground Crew Voice",
                    },
                    author: "WT Live Community",
                    banks: &[
                        "crew_dialogs_ground_zh.bank",
                        "_crew_dialogs_common.bank",
                        "crew_dialogs_ground_en.bank",
                    ],
                    size_mb: 268,
                    verified_version: "2.43",
                    version_current: true,
                    enabled: true,
                },
                MockSoundMod {
                    id: "snd-rwr-betty",
                    title: BiText {
                        zh: "现代战机 RWR 与 Betty 告警",
                        en: "Modern Jet RWR & Betty Warnings",
                    },
                    author: "AeroSound",
                    banks: &["aircraft_rwr.bank", "aircraft_cockpit_warnings.bank"],
                    size_mb: 94,
                    verified_version: "2.43",
                    version_current: true,
                    enabled: true,
                },
                MockSoundMod {
                    id: "snd-gup-crew",
                    title: BiText {
                        zh: "少女与战车 · 大洗车组语音包",
                        en: "Girls und Panzer · Oarai Crew Pack",
                    },
                    author: "Sensha-do Audio",
                    banks: &["crew_dialogs_ground_zh.bank", "_crew_dialogs_common.bank"],
                    size_mb: 224,
                    verified_version: "2.41",
                    version_current: false,
                    enabled: true,
                },
            ],
            sights: vec![
                MockSight {
                    id: "sight-1g46",
                    title: BiText {
                        zh: "1G46 现代主战激光测距通用炮镜",
                        en: "1G46 Modern MBT Universal Sight",
                    },
                    target_scope: "all_tanks",
                    is_universal: true,
                    blk_file: "1g46_universal.blk",
                    enabled: true,
                },
                MockSight {
                    id: "sight-emes15",
                    title: BiText {
                        zh: "Leopard 2 EMES-15 历史主炮瞄具",
                        en: "Leopard 2 EMES-15 Historical Reticle",
                    },
                    target_scope: "germ_leopard_2a7v",
                    is_universal: false,
                    blk_file: "emes15_leo2.blk",
                    enabled: true,
                },
                MockSight {
                    id: "sight-ztz99a",
                    title: BiText {
                        zh: "ZTZ99A 数字化火控准星",
                        en: "ZTZ99A Digital Fire-Control Sight",
                    },
                    target_scope: "cn_ztz_99a",
                    is_universal: false,
                    blk_file: "ztz99a_fcs.blk",
                    enabled: true,
                },
                MockSight {
                    id: "sight-tzf9b",
                    title: BiText {
                        zh: "二战德系 TZF-9b 三角测距镜",
                        en: "WWII German TZF-9b Sight",
                    },
                    target_scope: "germ_pzkpfw_VI_ausf_h1_tiger",
                    is_universal: false,
                    blk_file: "tzf9b_tiger.blk",
                    enabled: false,
                },
            ],
            localizations: vec![
                MockLocOverlay {
                    id: "loc-clean-killfeed",
                    title: BiText {
                        zh: "清爽击杀与命中提示",
                        en: "Clean Kill & Hit Messages",
                    },
                    target_csvs: &["menu.csv", "hud.csv"],
                    entry_count: 18,
                    base_version: "2.43",
                    base_synced: true,
                    enabled: true,
                },
                MockLocOverlay {
                    id: "loc-historical-units",
                    title: BiText {
                        zh: "全系载具历史全称修正",
                        en: "Historical Vehicle Full Names",
                    },
                    target_csvs: &["units.csv"],
                    entry_count: 342,
                    base_version: "2.43",
                    base_synced: true,
                    enabled: true,
                },
                MockLocOverlay {
                    id: "loc-missile-codes",
                    title: BiText {
                        zh: "北约 / 华约导弹代号规范化",
                        en: "NATO / Warsaw Missile Codes",
                    },
                    target_csvs: &["units_weaponry.csv"],
                    entry_count: 96,
                    base_version: "2.43",
                    base_synced: true,
                    enabled: false,
                },
                MockLocOverlay {
                    id: "loc-fun-killfeed",
                    title: BiText {
                        zh: "趣味战斗播报文本包",
                        en: "Playful Battle Callouts",
                    },
                    target_csvs: &["menu.csv"],
                    entry_count: 14,
                    base_version: "2.41",
                    base_synced: false,
                    enabled: false,
                },
            ],
        }
    }

    /// Computes overlapping `.bank` files across currently enabled sound packs.
    ///
    /// Both the pack map and each pack's conflicting `.bank` list are returned in
    /// deterministic sorted order so conflict badges stay stable across re-renders.
    pub fn sound_bank_conflicts(&self) -> BTreeMap<&'static str, Vec<&'static str>> {
        let mut providers: BTreeMap<&'static str, Vec<&'static str>> = BTreeMap::new();
        for pack in self.sounds.iter().filter(|p| p.enabled) {
            for &bank in pack.banks {
                let ids = providers.entry(bank).or_default();
                if !ids.contains(&pack.id) {
                    ids.push(pack.id);
                }
            }
        }
        let mut by_pack: BTreeMap<&'static str, Vec<&'static str>> = BTreeMap::new();
        for (bank, ids) in providers {
            if ids.len() > 1 {
                for id in ids {
                    by_pack.entry(id).or_default().push(bank);
                }
            }
        }
        by_pack
    }

    /// Counts distinct `.bank` filenames currently having > 1 enabled provider.
    pub fn distinct_bank_conflict_count(&self) -> usize {
        let mut providers: BTreeMap<&'static str, Vec<&'static str>> = BTreeMap::new();
        for pack in self.sounds.iter().filter(|p| p.enabled) {
            for &bank in pack.banks {
                let ids = providers.entry(bank).or_default();
                if !ids.contains(&pack.id) {
                    ids.push(pack.id);
                }
            }
        }
        providers.values().filter(|ids| ids.len() > 1).count()
    }

    /// Returns `(enabled, total)` counts for a manage category.
    pub fn category_counts(&self, category: ManageCategory) -> (usize, usize) {
        match category {
            ManageCategory::Skins => (
                self.skins.iter().filter(|i| i.enabled).count(),
                self.skins.len(),
            ),
            ManageCategory::Sounds => (
                self.sounds.iter().filter(|i| i.enabled).count(),
                self.sounds.len(),
            ),
            ManageCategory::Sights => (
                self.sights.iter().filter(|i| i.enabled).count(),
                self.sights.len(),
            ),
            ManageCategory::Localization => (
                self.localizations.iter().filter(|i| i.enabled).count(),
                self.localizations.len(),
            ),
        }
    }

    /// Total disk footprint (MiB) of enabled skins.
    pub fn active_skins_size_mb(&self) -> u32 {
        self.skins
            .iter()
            .filter(|s| s.enabled)
            .map(|s| s.size_mb)
            .sum()
    }

    /// Total overridden string entries across enabled localization overlays.
    pub fn active_loc_entries(&self) -> u32 {
        self.localizations
            .iter()
            .filter(|o| o.enabled)
            .map(|o| o.entry_count)
            .sum()
    }

    /// Whether `sound { enable_mod:b=yes }` is effectively on.
    pub fn sound_mod_flag_active(&self) -> bool {
        !self.vanilla_mode && self.sounds.iter().any(|s| s.enabled)
    }

    /// Whether `debug { testLocalization:b=yes }` is effectively on.
    pub fn localization_flag_active(&self) -> bool {
        !self.vanilla_mode && self.localizations.iter().any(|l| l.enabled)
    }

    /// Applies one of the quick mock loadouts on the Home page.
    pub fn apply_loadout(&mut self, loadout: MockLoadout) {
        self.loadout = loadout;
        self.vanilla_mode = false;
        match loadout {
            MockLoadout::Historical => {
                for s in &mut self.skins {
                    s.enabled = matches!(s.id, "skin-leo2a7v" | "skin-su27sm" | "skin-ztz99a");
                }
                for s in &mut self.sounds {
                    s.enabled = matches!(s.id, "snd-rcsm" | "snd-rwr-betty");
                }
                for l in &mut self.localizations {
                    l.enabled = matches!(l.id, "loc-clean-killfeed" | "loc-historical-units");
                }
            }
            MockLoadout::VoiceCombo => {
                for s in &mut self.skins {
                    s.enabled = matches!(s.id, "skin-leo2a7v" | "skin-ztz99a" | "skin-m1a2sep2");
                }
                for s in &mut self.sounds {
                    s.enabled = matches!(s.id, "snd-rcsm" | "snd-crew-ba" | "snd-gup-crew");
                }
                for l in &mut self.localizations {
                    l.enabled = matches!(l.id, "loc-fun-killfeed" | "loc-historical-units");
                }
            }
        }
    }

    /// Moves a sound pack up or down in priority order.
    pub fn move_sound_priority(&mut self, id: &str, delta: isize) -> Option<BiText> {
        let idx = self.sounds.iter().position(|s| s.id == id)?;
        let target = idx.checked_add_signed(delta)?;
        if target >= self.sounds.len() {
            return None;
        }
        let title = self.sounds[idx].title;
        self.sounds.swap(idx, target);
        Some(title)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_conflicts_update_when_overlapping_pack_is_disabled() {
        let mut store = MockStore::seeded();
        assert_eq!(store.distinct_bank_conflict_count(), 2);
        let conflicts = store.sound_bank_conflicts();
        assert!(conflicts.contains_key("snd-crew-ba"));
        assert!(conflicts.contains_key("snd-gup-crew"));

        store
            .sounds
            .iter_mut()
            .find(|s| s.id == "snd-gup-crew")
            .expect("gup pack")
            .enabled = false;
        assert_eq!(store.distinct_bank_conflict_count(), 0);
        assert!(store.sound_bank_conflicts().is_empty());
    }

    #[test]
    fn sound_conflicts_order_is_deterministic_across_calls() {
        let store = MockStore::seeded();
        let expected = vec!["_crew_dialogs_common.bank", "crew_dialogs_ground_zh.bank"];

        for _ in 0..64 {
            let conflicts = store.sound_bank_conflicts();
            assert_eq!(conflicts.get("snd-crew-ba"), Some(&expected));
            assert_eq!(conflicts.get("snd-gup-crew"), Some(&expected));
        }
    }

    #[test]
    fn priority_reorder_swaps_adjacent_packs_and_respects_bounds() {
        let mut store = MockStore::seeded();
        assert!(store.move_sound_priority("snd-rcsm", -1).is_none());
        assert!(store.move_sound_priority("snd-rcsm", 1).is_some());
        assert_eq!(store.sounds[1].id, "snd-rcsm");
    }

    #[test]
    fn vanilla_mode_suppresses_effective_config_blk_flags() {
        let mut store = MockStore::seeded();
        assert!(store.sound_mod_flag_active());
        assert!(store.localization_flag_active());
        store.vanilla_mode = true;
        assert!(!store.sound_mod_flag_active());
        assert!(!store.localization_flag_active());
    }

    #[test]
    fn loadouts_switch_enabled_sets_cleanly() {
        let mut store = MockStore::seeded();
        store.apply_loadout(MockLoadout::Historical);
        assert_eq!(store.distinct_bank_conflict_count(), 0);
        store.apply_loadout(MockLoadout::VoiceCombo);
        assert_eq!(store.distinct_bank_conflict_count(), 2);
    }
}
