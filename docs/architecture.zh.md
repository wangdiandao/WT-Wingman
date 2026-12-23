# 系统架构设计

[English](architecture.md) | 中文

战雷小帮手（WT-Wingman）是一款基于 **Rust** 与 **GPUI（`gpui-material`）** 原生构建的《战争雷霆》桌面辅助软件。当前聚焦 **Windows** 平台，并在底层保留跨平台抽象边界，以便后续扩展 macOS 与 Linux 支持。

架构设计的核心目标为：**强模块化、编译期单向依赖约束、游戏文件绝对无损安全，以及易于增量演进**。任何单个 UI 页面、压缩包解析器、部署策略、`.blk` 处理器或文本覆写编译阶段均可独立测试、替换与升级。

<a id="core-architectural-principles"></a>

## 1. 核心架构原则

1. **严格用户态文件级边界（零反作弊风险）**：WT-Wingman 始终以普通用户权限运行，仅操作《战争雷霆》官方公开支持的 **6 类**文件级自定义目录与开关（`UserSkins/`、`sound/mod/`、现代按账号 UID 的 `<Documents>\My Games\WarThunder\Saves\<UID>\production\UserSights` 与旧版 `<WT_ROOT>/UserSights/`、`lang/` 下的 `localization.blk` / `*.csv`、自定义机库 `<WT_ROOT>/<hangar>.blk` 及可选 `content/pkg_local/` 自定义地图/资产、`<WT_ROOT>/UserMissions/` 自定义任务与试车场 `*.blk` / `usr_*.csv` / 可选 `content/`，以及 `config.blk` 公开字段 `sound.enable_mod`、`debug.testLocalization` 与顶层 `hangarBlk`）。严禁请求无必要提权、严禁读写游戏进程内存、严禁 DLL 注入或任何 Hook 机制。
2. **后端无头化（Headless Core）**：全部 `.blk` 解析、压缩包校验、Mod 资源库索引、音效 `.bank` 冲突解析、文本 CSV 编译、机库/任务部署与游戏目录对账逻辑均沉淀在零 UI 依赖的底层 Crate 中；UI 层仅为只读状态投影与命令派发器。
3. **UI 垂直功能切片（Feature-Sliced UI）**：严禁全局“上帝视图 / 上帝状态 / 全局弹窗大枚举”。每个业务域（`overview`、`skins`、`sounds`、`sights`、`localization`、`hangars`、`missions`、`settings`）独占自身 GPUI `Entity` 或状态切片、局部搜索/草稿状态、滚动句柄与作用域内 `SideSheet` / 确认框。
4. **编译期单向依赖 DAG**：通过 Cargo Workspace 严格约束依赖方向，阻断循环依赖与 UI 状态向领域层倒灌。
5. **单写者 CQRS + 分域切片投影**：全部写操作经由强类型 `AppCommand` 串行提交至 `AppCoordinator`；读路径无锁访问按业务域拆分的 `ArcSwap<AppSnapshot>` 切片并附带独立单调版本号（`Revision`），确保单域变更只触发订阅视图重绘。
6. **独立受管资源库 + 事务化播放集部署**：原始 Mod 资产统一托管在游戏目录之外的独立备份/资源库目录（默认位于程序安装目录下，可自定义）；向游戏目录部署时通过部署账本、原子落盘、修改前备份与失败回滚机制保证启用、停用与**播放集（Playset）** / **纯净模式（Vanilla）** 切换绝不破坏玩家原有文件。

<a id="system-topology-and-execution-domains"></a>

## 2. 系统拓扑与执行域

应用运行在单一普通用户权限桌面进程中，内部划分为**两个执行域**（经由进程内零序列化桥接层通信），并对外部文件系统严格限定在两个受控根目录内：

```mermaid
flowchart TD
    subgraph UserProc["wt-wingman 主进程 (仅普通用户权限)"]
        subgraph UILoop["执行域 1: GPUI 主线程 (原生渲染 / 事件循环)"]
            Shell["AppShell (顶部导航 / CommandPalette / SideSheetHost / 拖放导入 / Toast)"]
            subgraph FeatureModules["独立 UI 功能模块 (垂直切片，互不耦合)"]
                ModOverview["feature::overview"]
                ModSkins["feature::skins"]
                ModSounds["feature::sounds (音效)"]
                ModSights["feature::sights"]
                ModLoc["feature::localization"]
                ModHangars["feature::hangars"]
                ModMissions["feature::missions"]
                ModSettings["feature::settings"]
            end
            UIKit["wingman-ui-kit (M3 主题 / 虚拟列表 / 2D 纹理与炮镜 Canvas 预览)"]
            Store["UiStore (分域 Revision 切片投影)"]

            Shell --> FeatureModules
            FeatureModules --> UIKit
            FeatureModules --> Store
        end

        subgraph Bridge["进程内零序列化桥接层"]
            CmdBus["CommandBus (mpsc::Sender<AppCommand>)"]
            SnapStore["SnapshotStore (ArcSwap<AppSnapshot> + DomainDirtyEvent)"]
        end

        subgraph TokioCore["执行域 2: Tokio 后台异步运行时"]
            Coord["AppCoordinator (单写者状态机与领域编排)"]
            Game["GameDiscovery & ProcessGuard (wingman-game)"]
            Mods["ModLibrary, Sniffer & Deployer (wingman-mods)"]
            Loc["LocalizationEngine (wingman-loc)"]
            Blk["BlkPatcher (wingman-blk)"]
            Cfg["ConfigManager & SQLite 资源库索引 (wingman-config)"]
            Sys["SystemAdapter (wingman-sys)"]

            Coord --> Game
            Coord --> Mods
            Coord --> Loc
            Coord --> Cfg
            Coord --> Sys
            Game --> Blk
            Mods --> Blk
        end

        FeatureModules -- "dispatch(AppCommand)" --> CmdBus
        CmdBus --> Coord
        Coord -- "publish domain slice" --> SnapStore
        SnapStore --> Store
    end

    subgraph LibRoot["受管资源库 / 备份目录 (默认位于程序安装目录，与游戏目录隔离)"]
        LibFiles["library/{skins,sounds,sights,hangars,missions}/ | previews/{skins,sounds,sights,hangars,missions}/ | loc_workspaces/ | backups/"]
        MetaDb["settings.toml | local.toml | library & ledger"]
    end

    subgraph GameRoot["《战争雷霆》受控自定义表面 (仅限官方 6 类白名单路径)"]
        ConfigBlk["<WT_ROOT>/config.blk (+ config.blk.wt-wingman.bak)"]
        UserSkins["<WT_ROOT>/UserSkins/"]
        SoundMod["<WT_ROOT>/sound/mod/"]
        UserSights["UserSights (Saves/<UID>/production/UserSights + 旧版 <WT_ROOT>/UserSights)"]
        LangDir["<WT_ROOT>/lang/ (localization.blk 挂载 + *.csv)"]
        Hangars["<WT_ROOT>/<hangar>.blk (+ 可选 content/pkg_local/)"]
        UserMissions["<WT_ROOT>/UserMissions/ (*.blk + usr_*.csv + 可选 content/)"]
    end

    Cfg <--> MetaDb
    Mods <--> LibFiles
    Loc <--> LibFiles
    Game -- "无损局部修改 (enable_mod / testLocalization / hangarBlk)" --> ConfigBlk
    Mods -- "硬链接 / 联接 / 校验复制" --> UserSkins
    Mods -- "优先级解析部署 .bank" --> SoundMod
    Mods -- "按 UID / 载具目标部署 .blk" --> UserSights
    Loc -- "localization.blk 挂载 / 原子 CSV 写入" --> LangDir
    Mods -- "单选机库部署 + 账本追踪" --> Hangars
    Mods -- "多选任务与试车场部署 + 账本追踪" --> UserMissions
```

<a id="workspace-module-layout-and-dependency-dag"></a>

## 3. Workspace 模块划分与依赖拓扑

规划中的多 Crate Workspace 在编译期强制单向 DAG（进入实现后由自动化 Workspace DAG 集成测试持续守护）：

```mermaid
flowchart BT
    blk["wingman-blk"]
    cfg["wingman-config"]
    sys["wingman-sys"]
    game["wingman-game"]
    mods["wingman-mods"]
    loc["wingman-loc"]
    core["wingman-core"]
    uikit["wingman-ui-kit"]
    app["wingman-app"]

    game --> blk
    game --> sys
    mods --> blk
    mods --> cfg
    mods --> sys
    loc --> cfg
    core --> blk
    core --> cfg
    core --> game
    core --> mods
    core --> loc
    core --> sys
    app --> core
    app --> uikit
```

### 各 Crate 职责与边界红线

| Crate | 类型 | 核心职责 | 依赖约束与解耦红线 |
| :--- | :--- | :--- | :--- |
| `wingman-blk` | lib | 无损/保区间《战争雷霆》`.blk` 词法与语法解析器、UTF-8/BOM/GB18030 解码与只读二进制 `.blk` 解码（BBF3/Fat/Slim）、局部修补器（`config.blk` 含 `sound.enable_mod` / `debug.testLocalization` / 顶层 `hangarBlk` 增改删、`localization.blk`、炮镜常用参数 `SightParamPatch`、机库 `HangarParamPatch`、`dof`/`env`/`weather` 与任务玩家载具替换）、语义分类器（区分涂装含 `set_tex.param`/`from` 载具回退、炮镜、本地化配置、机库、任务含 `imports`/`player_unit_class`）及扩展炮镜几何解析器（`SightGeometry`：`drawLines`、`drawCircles`、`drawTexts`、`drawQuads`、`crosshair_hor_ranges`、`crosshairLightColor`、`ballistics`、`rangefinder*` 与 `radial`） | 纯 Rust 实现，零 OS / 网络 / UI 依赖；完整保留无关块的注释与排版 |
| `wingman-config` | lib | 双域配置模型（`SyncableConfig` / `LocalMachineConfig` 含多 UID 同步 `extra_user_sights_dirs`）、**播放集（Playset）** 模型（含内置虚拟 `Vanilla / 纯净模式` 与多套自定义播放集新建/复制/删除，支持 6 类受管资源：多选涂装/音效/炮镜/文本/任务与**互斥单选机库**）、仅含真实提取元数据与可选外部预览/用户标注（`preview_image`、`preview_dimensions`、`favorite`、`tags`、`source_url`）的 Mod 资源库索引、`<data_root>/previews/` 路径边界与部署账本、原子落盘与 `.bak` 自愈 | 不依赖 UI 或游戏进程；默认将备份/资源库与预览图落于程序安装目录下（可由设置、`--data-dir` 或环境变量覆盖），绝不写入 `<WT_ROOT>` |
| `wingman-sys` | lib | 操作系统原生抽象（优先交付 Windows，保留 macOS/Linux Trait 边界）：NTFS 硬链接与目录联接、同卷判断、运行进程检测（`aces.exe` / `aces-min-cpu.exe` / `aces-be.exe`）、资源管理器定位/外部打开、程序目录可写探测与单实例锁 | 屏蔽平台细节，提供可 Mock 的无头测试后端 |
| `wingman-game` | lib | 多源《战争雷霆》安装目录探测（Steam `libraryfolders.vdf` + App `236390`、Gaijin 独立版注册表与 `%LOCALAPPDATA%\WarThunder`、Epic Games 清单、常见磁盘路径、手动选择）、版本读取（`content/pkg_main.ver` / `warthunder.yup` / PE 版本）、游戏本体 `masterbank.bank` FMOD 版本探测、现代多账号 UID 与旧版 `UserSights` 路径探测、`UserMissions/` 与受账本追踪的机库根目录/自定义资产路径边界、游戏启动器及带改前备份、一键还原备份与只读检测的 `config.blk` 开关管理（`enable_mod`、`testLocalization`、`hangarBlk`） | 严格路径白名单边界：绝不读写已校验自定义表面之外的任何游戏文件 |
| `wingman-mods` | lib | 领域模型、基于内容的 6 类资源嗅探器（`wingman-mods::sniff`）与多格式安全摄取（`.zip` / `.rar` / `.7z` / 原始文件夹 / 独立 `.blk`·`.csv`·`.bank` + 单层嵌套压缩包探测）、可执行文件过滤/拦截（`.exe`/`.dll`）、语义消歧与多变体选择、**重复/更新检测与保留原元数据的原地替换**、**统一两阶段本地游戏表面扫描与纳管（`wingman-mods::adopt`，`scan_local_game_surfaces` + `commit_adopt_candidates` 覆盖全部 6 类官方表面）**、**无头外部预览图管线**（`<data_root>/previews/<kind>/<mod_id>.webp` + 轻量缩略图 `.thumb.webp`、自动提取压缩包预览图与涂装主 DDS 2D 回退）、涂装 `DdsTextureInfo`（含缺失 Mipmap 诊断）与孤儿纹理清理、音效 FMOD 格式版本兼容校验、`.bank`/`.assets.bank` 成对联动与跨包错配检测、`masterbank` 高风险与语言/国家后缀标签、`SoundDomainTag` 分组与冲突优先级分层、炮镜 `SightGeometry` 加载与多炮镜冲突检测、多 UID `UserSights` 同步部署、机库 `adopt_existing_hangars` / 互斥部署与缺失资产/`imports` 校验、任务 `usr_*.csv` 标题读取与玩家载具替换、受检原始 `.blk` 读写、事务化播放集对账与纯净模式回滚 | 仅针对注入的根目录执行纯领域与文件系统操作，可在临时模拟游戏目录上 100% 无头测试 |
| `wingman-loc` | lib | 流式分号分隔 CSV 读写器（UTF-8 / BOM / GB18030、`\r\n`/`\n`/`\r`、原样保留 `\t` 与 `U+200B`）、按播放集隔离的轻量来源追踪工作区（`LocWorkspace`）、跨文件模糊搜索、`<color>` 与占位符（`{var}`/`%s`/`%d`）校验、`LocBaseFingerprint` 基底过期检测、`locTableFull` 诊断、跨语言列复制与范式 A 独立文本包导出、**三方 Diff（官方基底 / 当前工作区 / 导入包）与冲突合并**、**范式 A 原生 `localization.blk` 模块化叠加挂载**（绝不覆写官方 CSV 且不向游戏写入私有元数据）、多变体 CSV 域推断、`pack.json` 文本包解析与任务专用 `usr_*.csv` 隔离 | 永不破坏官方原始 CSV 或向 `<WT_ROOT>/lang/` 写入私有字段；确定性输出并附带结构化诊断 |
| `wingman-core` | lib | 单写者 `AppCoordinator` / `WingmanCore`、强类型 `AppCommand` 调度、仅含真实数据的分域 `AppSnapshot` 发布（覆盖全部 6 类受管资源及外部预览路径/尺寸）、播放集创建/复制（含文本工作区克隆）/删除/切换、预览图写入/DDS 生成/清除、收藏/标签/来源链接管理、涂装孤儿清理与通用原始 `.blk` 校验保存、音效按音频域批量开关与成对 `.bank` 联动、炮镜常用参数无损修补与冲突计算、机库纳管/`dof`·`env`·`weather` 修补、任务玩家载具替换、文本校验/范式 A 导出/跨语言复制、多选批量启停/打标签/删除、`SightGeometry` 读取、后台嗅探导入/重复替换与部署对账、游戏启动、`config.blk` 备份还原、配置/工作区 `.zip` 备份与导入、脱敏诊断 `.zip` 导出与 SHA-256 校验 | **严禁依赖任何 GPUI / `gpui-material` Crate**；支持 100% 无头集成测试 |
| `wingman-ui-kit` | lib | 基于 `gpui-material` 的设计系统薄层：动态主题投影、分段容器与主控胶囊复合件、虚拟列表/网格辅助、原生 2D 预览与炮镜 Canvas 渲染辅助 | 隔离上游 `gpui-material` API 演进；**不含任何业务领域状态** |
| `wingman-app` | bin | 桌面组合根与垂直功能切片 UI（`shell` + `components/`（含自适应 `PreviewPane` 与灯箱、`SightCanvas` 准星画布、`ImportSheet` 与 5 类详情 `SideSheet`）+ `features/{overview,skins,sounds,sights,localization,hangars,missions,settings}/`）、Tokio ↔ GPUI 桥接与全局拖放导入流 | 各 `feature` 模块**禁止互相 import 内部实现**，统一经由 `AppCommand` / `UiStore` / `ShellHandle` 通信 |

<a id="feature-sliced-ui-architecture"></a>

## 4. UI 层模块化与解耦架构（`wingman-app`）

规划中的 `crates/wingman-app/src/` 目录布局：

```text
crates/wingman-app/src/
├── main.rs                  # 入口：Windows GUI 子系统标记，委托 bootstrap 启动
├── bootstrap.rs             # 崩溃记录 panic hook、单实例锁、Tokio + GPUI 桥接装配
├── crash.rs                 # 写入 logs/crash-*.log，启动时一次性展示崩溃恢复提示
├── bridge/
│   ├── store.rs             # UiStore：按域持有 Arc<*Slice> 与分域 Revision 订阅
│   └── commands.rs          # CommandDispatcher 异步派发与优先级感知 Snackbar / 错误回流
├── shell/
│   ├── window.rs            # 主窗口根视图（顶部 Expressive 导航胶囊 + Outlet + 几何持久化）
│   ├── nav.rs               # 声明式 RouteDescriptor 注册表与图标缓存
│   ├── sheet_host.rs        # SideSheetHost、ConfirmDialogHost、ModalDialogHost
│   ├── drop_overlay.rs      # 全局拖放导入浮层与智能导入确认抽屉（含导入前预览与重复替换）
│   ├── crash_notice.rs      # 一次性「上次意外退出」提示横幅
│   └── update_dialog.rs     # 应用内更新弹窗（CHANGELOG 展示与 SHA-256 校验安装）
├── components/              # 跨资源复用的纯展示/交互组件（零跨 feature 状态耦合）
│   ├── preview_pane.rs      # 统一 4:5（384×480px）SideSheet 预览组件（竖/方图 Cover、横图 Contain + 灯箱 + Ctrl+V/拖放）
│   ├── sight_canvas.rs      # 基于 wingman-blk::SightGeometry 的批处理 GPU 原生 Canvas 准星预览（Loading/Ready/Error 等高光学框 + 全窗口交互式准星灯箱）
│   ├── import_sheet.rs      # 导入确认抽屉（附带预览图/炮镜 Canvas、多变体与重复替换选择）
│   ├── adopt_sheet.rs       # 本地游戏目录纳管确认抽屉（两阶段扫描全 6 类表面、按项勾选与重复/模板提醒）
│   ├── playset_menu.rs      # 196px 等宽播放集菜单（新建 / 复制 / 删除）
│   └── *_detail_sheet.rs    # 5 类资源 432px 贴边 SideSheet（内置 24px 水平内边距 → 精确 384×480px 4:5，上下项切换、内联启停、收藏、自定义标签、可选来源链接）
└── features/                # 各功能域完全自治，零交叉依赖
    ├── overview/            # 首页状态、播放集下拉菜单（含纯净模式）、config.blk 摘要、6 类资源汇总
    ├── skins/               # 响应式 3/2 列动态精确 4:5 竖向海报卡片（实测列宽 `round(card_w×5/4)` 通栏 Role::Button 预览框 + 快捷收藏）、排序/收藏/标签筛选、多选批量操作、SkinDetailSheet（可点击载具筛选）
    ├── sounds/              # 音效优先级列表（64px 行 + 渐进缩略图 + 快捷收藏 + Role::Button 整行点击/拖拽）、SoundDetailSheet（乐观局部状态防闪烁 + SoundDomainTag 分组开关）与生效映射抽屉
    ├── sights/              # 响应式 3/2 列动态精确 4:5 竖向海报卡片、多选批量操作、乐观即时打开 SightDetailSheet（`预览图 / 炮镜` 分段切换 + 准星灯箱 + 折叠载具胶囊）
    ├── localization/        # 左侧文件导航（含收藏文本）+ 虚拟化 CSV 直编表、后台跨文件模糊搜索、来源撤回、全宽 Diff 审查与应用
    ├── hangars/             # 自定义机库互斥单选 4:5 竖向海报卡片、入口 .blk 与自定义 content/ 资产信息
    ├── missions/            # 自定义任务与试车场多选 4:5 竖向海报卡片、多选批量操作、.blk / usr_*.csv / content/ 资产信息
    └── settings/            # 游戏目录探测与选择、备份/资源库目录、部署策略、界面语言
```

### UI 解耦红线

1. **分域只读快照（Sliced Snapshot Projection）**：`AppSnapshot` 按业务域拆分为独立 `Arc` 子树并附带单调 `Revision`，所有字段严格源自真实游戏/压缩包文件或用户显式录入的可选标注，严禁构造假数据；全部 5 类资源视图切片均投影可选的外部预览路径（`1600px` 主图供 `4:5` 网格卡片、`SideSheet` 与灯箱共享高清纹理缓存，`640px` `.thumb.webp` 供紧凑 `44×44px` 音效行使用）、持久化 `[width, height]` 尺寸（供 UI 零解码判定 `w/h <= 1.15` Cover 与 `w/h > 1.15` Contain）以及可选 `favorite` / `tags` / `source_url`：
   - `overview: Arc<OverviewSlice>`（当前游戏目录、客户端来源、版本、运行态、`config.blk` 开关含 `hangarBlk`、当前激活播放集/纯净模式、6 类资源计数与磁盘统计）
   - `skins: Arc<SkinsSlice>`（涂装索引、载具 ID、缺失纹理告警、预览/标注元数据、计数）
   - `sounds: Arc<SoundsSlice>`（当前播放集按优先级排序的音效包——覆盖语音包、VWS、武器/引擎/击杀音效与音乐，游戏本体 `game_fmod_version`、每包 `fmod_format_version` / `fmod_incompatible` / `locales` / `has_masterbank`、`.bank` `SoundDomainTag` 音频域分类、冲突图、跨包 `pair_mismatches`、最终生效文件映射、预览/标注元数据）
   - `sights: Arc<SightsSlice>`（炮镜索引、目标作用域、`sight_conflicts` 多炮镜冲突列表、检测到的多 UID / 旧版 `UserSights` 路径、预览/标注元数据；`SightGeometry` 按需由 `WingmanCore` 异步加载并通过单调请求代次 `sight_geometry_req_gen` 丢弃过期结果）
   - `localization: Arc<LocalizationSlice>`（`lang/` 与 `localization.blk` 健康度、`base_stale` 基底过期态与 `locTableFull` 诊断、官方 CSV 文件及修改统计、来源批次摘要与当前播放集已修改词条计数）
   - `hangars: Arc<HangarsSlice>`（机库索引、入口 `<hangar>.blk`、可选伴生任务 `.blk`、自定义 `content/pkg_local/` 标记、缺失资产/`imports` 校验、单播放集互斥单选激活态、预览/标注元数据）
   - `missions: Arc<MissionsSlice>`（自定义任务与试车场索引、任务 `.blk` 清单、`usr_*.csv` 本地化标题与自定义 `content/` 标记、`player_unit_class` 与缺失资产/`imports` 校验、单播放集多选启用态、预览/标注元数据）
   - `settings: Arc<SettingsSlice>`（游戏目录列表、多 UID `extra_user_sights_dirs`、备份/资源库目录、部署策略、语言与启动恢复 `StoreNotice`）
2. **局部状态私有化**：输入框、搜索词、排序方式、收藏/标签筛选态、多选集合、图片/准星灯箱开关、音效 `.bank` 乐观切换状态（`pending_bank_disabled` 避免回弹闪烁）、炮镜 Canvas 视图状态（日夜/照明/多 `.blk`、单调请求代次、目标胶囊展开态）、滚动句柄与未保存表单草稿全部归属各自 `Feature` / 组件的局部状态。
3. **宿主化浮层（消灭全局 `ActiveModal`）**：`AppShell` 仅提供 `ShellHandle::open_sheet(...)` 与 `ShellHandle::confirm(...)`，功能切片提交自包含视图 Entity，增删面板无需改动全局枚举。

<a id="core-backend-subsystems"></a>

## 5. 核心后端子系统架构

### 5.1 多源游戏探测、双路径 `UserSights` 与 `config.blk` 安全保护（`wingman-blk` & `wingman-game`）

- **多源客户端自动探测**：`wingman-game` 按优先级合并并规范化去重以下来源，并校验真实根目录标志（`config.blk`、`aces.exe` / `win64/aces.exe` 等）与游戏版本（`content/pkg_main.ver` → `warthunder.yup` → PE `FileVersion`）：
  1. **Steam**：读取 `HKCU` / `HKLM` 注册表、Steam Uninstall（`Steam App 236390`）、`steamapps/libraryfolders.vdf` 与 `appmanifest_236390.acf`；
  2. **Gaijin 独立版**：读取 Windows Uninstall 与 `Software\Gaijin\WarThunder` 注册表项及 `%LOCALAPPDATA%\WarThunder`；
  3. **Epic Games**：解析 `%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests\*.item` 清单；
  4. **常见磁盘路径扫描**与**用户手动选择**（支持多客户端登记并激活单一目标）。
- **现代多账号 UID 同步与旧版 `UserSights` 双路径及任务/机库路径边界**：现代版《战争雷霆》按玩家账号 UID 将自定义炮镜存放在 `<Documents>\My Games\WarThunder\Saves\<UID>\production\UserSights`（兼容 Windows 重定向「文档」目录），支持同时向主目录与 `extra_user_sights_dirs` 配置的附加 UID 目录同步部署，并保留对旧版 `<WT_ROOT>/UserSights/` 的探测与兼容部署；`wingman-game` 同步纳管官方 `<WT_ROOT>/UserMissions/` 目录，支持直接启动游戏，并允许部署严格受部署账本追踪的机库根文件 `<WT_ROOT>/<hangar>.blk`（及伴生任务 `.blk` 与 `content/pkg_local/` 自定义资产）。
- **无损 `.blk` 修补、只读二进制解码与安全写入**：`wingman-blk` 采用保留源码区间的解析与局部替换策略，支持 UTF-8 / BOM / GB18030 解码及**只读二进制 `.blk` 解码（BBF3 / Fat / Slim）**；修改 `sound { enable_mod:b=yes }`、`debug { testLocalization:b=yes }`、顶层 `hangarBlk:t="<hangar>.blk"`（启用机库时设置/更新，停用或纯净模式时无损移除）、`localization.blk` 或炮镜/机库/任务参数时完整保留玩家原有注释、画质配置与无关块。每次写入 `config.blk` 前，`wingman-game` 强制检查游戏进程（`aces.exe`、`aces-min-cpu.exe`、`aces-be.exe`）未运行、检测只读属性（遇到只读时明确报错提示，绝不静默强改）、先备份 `config.blk.wt-wingman.bak`（并支持一键从备份还原），再经由 `tempfile -> sync_all -> atomic rename` 落盘。

### 5.2 基于内容的资源嗅探、安全摄取与播放集部署（`wingman-mods`）

- **多格式压缩包与原始载荷摄取**：不盲信扩展名，基于魔数（Magic Bytes）识别并支持：
  - `.zip`：文件名按 `UTF-8 bit 11 → Info-ZIP Unicode 扩展字段（0x7075）→ 严格 UTF-8 → GB18030` 逐级回退解码，兼容中文压缩包；
  - `.rar`：基于 `unrar` 同时支持 **RAR4 Solid** 与 **RAR5**；
  - `.7z`：基于 `sevenz-rust2` 原生解码；
  - **原始文件夹**与**独立单文件**（`.blk` / `.csv` / `.bank`）；
  - **单层嵌套压缩包与目录内压缩包探测（最大深度 1）**：当外层压缩包或原始目录无直接 Mod 载荷但包含 1 个或多个内层 `.zip`/`.rar`/`.7z`（可附带 README/预览图）时，自动在共享安全预算内穿透 1 层完成嗅探与导入，并保留外层预览图作为回退封面；对加密包（`PasswordProtected`）与缺分卷包（`MultiVolumeIncomplete`）输出细分诊断。
- **安全护栏与可执行文件拦截**：解压前强制执行路径规范化校验（拒绝 `..`、绝对路径、盘符前缀、Windows 保留设备名与符号链接逃逸）、条目数上限与解压总字节预算；严格过滤/拦截可执行文件（`.exe` / `.dll` 及脚本/安装包）——混入有效 Mod 的安装器予以剥离并附带告警，纯可执行文件包直接拒绝导入。
- **语义 `.blk` / `.csv` 消歧、混合包聚合与多变体选择（`wingman-mods::sniff`）**：
  - 结合 `wingman-blk` 与 `wingman-loc` 语义分类（按目录桶分层采样防止大包截断漏检），一等识别并归类全部 **6 类官方受管资源**，且支持**混合类别合集包**（同包内同时包含涂装、音效、炮镜、文本、机库或任务时，按类聚合产出全部可选 `ImportVariant`，不再因单类别排他而吞掉其余载荷）：
    1. **音效（`sound/mod/*.bank`）**：涵盖语音包（车组语音）、语音告警（`Vws` / RWR）、武器/引擎/击杀音效与音乐等 FMOD `.bank` 资源，校验 FMOD 文件头并跳过通用 `sound`/`mod` 路径段提取变体名；
    2. **涂装（`UserSkins/`）**：含 `replace_tex`/`set_tex` 的 `.blk` + `.dds`/`.tga`，校验缺失纹理、缺失 `.blk` 及 `.tga`↔`.dds` 扩展名错配；
    3. **炮镜（`UserSights/`）**：含 `crosshair*`/`drawLines`/`drawQuads`/`matchExpClass` 的炮镜 `.blk`，识别带 `UserSights/<载具>/` 外壳及无外壳 `<载具 ID>/*.blk` 目录结构，并回退解析首个有效文本 `.blk` 准星几何；
    4. **文本（`lang/`）**：`localization.blk`（支持多套范式 A 变体）、`*.csv`（校验有效语言列）与 `pack.json` 自定义本地化文本；
    5. **机库（`<WT_ROOT>/<hangar>.blk` + 可选 `content/pkg_local/`）**：`BlkKind::Hangar` 入口机库 `.blk`（支持同包多套机库变体、可选伴生机库任务 `.blk` 与 `content/pkg_local/` 自定义地图/资产），作为一等受管类型直接入库；
    6. **任务 / 自定义任务与试车场（`UserMissions/`）**：`BlkKind::Mission` 任务 `.blk`（含多 `.blk` 试车场如 TankPolygon）+ 可选 `usr_*.csv` 任务文本 + 可选 `content/` 资产，作为一等受管类型直接入库；
  - 纯 `.exe`/`.dll` 工具与安装包仍直接拒绝导入；混入有效 Mod 的安装器予以剥离并告警；缺失 `.blk` 的残缺涂装、二进制 `.blk` 与无效 `.bank` 明确提示而不误入库；
  - 面对**多变体载荷**（如分目录存放的多版本同名 `.bank`、包含多款载具目录的涂装合集、含多套可选文件的自定义文本 CSV、多套机库版本），自动拆分为可选的 `ImportVariant` 交由用户选择，绝不静默互相覆盖。
- **导入前预览与变体级内容指纹去重/替换**：嗅探阶段同步提取压缩包/目录中的附带预览图（`preview.*`/`cover.*`/`screenshot.*` 等）或炮镜 `SightGeometry` 供 `ImportSheet` 进行导入前可视化预览，并计算每个 `ImportVariant` 的轻量级内容指纹与现有受管库执行**变体级重复/更新匹配**（精确区分内容完全一致 `IdenticalContent` 与同名/高重叠更新）；当检测到已有 Mod 时，用户可选择**「替换已有 Mod」**（原子替换受管载荷并按需对账，同时完整保留原 `id`、封面图、收藏、自定义标签、来源链接及所有播放集绑定）或**「作为新 Mod 导入」**。
- **统一两阶段本地游戏表面扫描与无损纳管（`wingman-mods::adopt`）**：取代直接落盘的盲扫，采用「**只读扫描 → 用户在 `AdoptSheet` 确认勾选 → 提交纳管**」两阶段链路：
  - **第一阶段（`scan_local_game_surfaces`，严格只读，零写入 `<WT_ROOT>` 与 `UserSights/`）**：统一扫描全部 **6 类官方表面**并产出 `LocalScanReport`（含 `AdoptCandidate` 与 `AdoptSkippedItem`）：① **涂装（`UserSkins/`）**：按匹配 `ledger.game_dir` 跳过已托管目录，支持 1 层外包目录，标记默认/空 `template_*` 与资源库重复项（`selected_by_default = false`）；② **音效（`sound/mod/`）**：校验 FMOD 文件头并告警无效/子目录 `.bank`，按主 `SoundDomainTag` 音频域分组并生成无冲突名称，结合指纹与 `.bank` 重叠去重；③ **炮镜（`UserSights/`）**：遍历全部已发现的按账号 UID `Saves/<UID>/production/UserSights` 与旧版 `<WT_ROOT>/UserSights`，严格仅在 `ledger.user_sights_dir` 匹配当前扫描目录时跳过已托管项（消除跨 UID 账本误判），将官方内置瞄具预设目录（如 `tank_sight_presets/`）按 `OfficialGameFile` 跳过，对游戏自动生成的未自定义 `sight_1.blk` 模板标记 `TemplateSightFile` 并默认不勾选（`selected_by_default = false`），识别根目录/1 层/嵌套 `.blk`，并将 `>= 3` 个载具子目录的多载具目录聚合为单个结构化 `AdoptCandidate`；④ **任务（`UserMissions/`）**：跳过账本已托管项，为散落 `.blk` 自动绑定伴生 `usr_*.csv`，支持多 `.blk` 子目录并校验 `BlkKind::Mission`；⑤ **机库（`<WT_ROOT>/*.blk` + `config.blk` `hangarBlk`）**：读取当前 `hangarBlk` 并高亮激活中的自定义机库，扫描根目录非官方 `BlkKind::Hangar` `.blk` 并绑定伴生 `hangarMission` `.blk`；⑥ **文本（`<WT_ROOT>/lang/localization.blk`）**：检出非官方表且不在 `wt_wingman/` 下的第三方范式 A 叠加 CSV，返回源路径与元数据供前端引导进入三方 Diff 审查。
  - **第二阶段（`commit_adopt_candidates`）**：仅将用户选中的候选项安全复制到受管 `library/`（文本候选项返回源路径元数据以衔接 Diff 审查），由 `WingmanCore::scan_local_surfaces` / `WingmanCore::commit_adopt_candidates` 驱动缓存、按需持久化、可选启用至指定播放集与局部表面对账。
- **外部隔离预览图管线（零游戏污染）**：5 类资源（涂装、音效、炮镜、机库、任务）的预览图由 `wingman-mods` 无头解码并直接从原图执行单次高质量等比缩放（`<= 4096px` 使用 Lanczos3，`> 4096px` 使用 CatmullRom，避免二次重采样发糊），通过原子写盘保存为 `<data_root>/previews/<kind>/<mod_id>.webp`（主图长边上限 `1600px` 无损 WebP，由动态 `4:5` 竖向海报卡片、`384×480px` 抽屉与灯箱共享 GPUI 纹理缓存，杜绝旧缩略图、细长竖图或高分屏放大发糊）与紧凑列表缩略图 `.thumb.webp`（长边上限 `640px`，供 `44×44px` 音效行以 `ObjectFit::Cover` 渲染），同时在索引记录 `[width, height]` 供 UI 在统一的 `4:5` 预览框中零解码判定竖/方图 `Cover`（`w/h <= 1.15`）或横图 `Contain`（`w/h > 1.15`）。支持导入自动提取、涂装无封面时的主 DDS 2D 预览生成回退、以及剪贴板 `Ctrl+V`/拖放/文件选择器替换（更新或清除后同步失效 GPUI 图像缓存）；删除 Mod 时同步清理对应预览文件，全程绝不向 `<WT_ROOT>` 写入任何预览文件。
- **播放集（Playset）事务化部署、账本与 6 类资源规则**：
  - 托管资源默认按类型存入游戏目录外的受管库；内置虚拟态 **`Vanilla / 纯净模式`**（`active_playset_id = None`）与多个命名 **播放集（Playset）**（支持新建、**复制播放集**完整克隆全部资源启停/音效顺序/禁用 `.bank`/激活机库及文本工作区、以及删除）统一驱动部署对账（`reconcile_playset`）；
  - 切换播放集或进入纯净模式时，**仅清理部署账本登记的路径**（并安全卸载 WT-Wingman 写入的 `localization.blk` 条目及移除 `config.blk` 顶层 `hangarBlk`），绝不误删游戏本体或玩家未纳管的私有文件；
  - 游戏目录内始终创建真实物理目录（禁止使用带 `FILE_ATTRIBUTE_REPARSE_POINT` 的目录联接或文件符号链接，确保 Dagor 引擎稳定扫描）；同卷默认使用文件级 NTFS 硬链接实现零空间冗余与毫秒级启停，跨卷或配置为始终复制时自动回退至快速复制，并在设置页按同盘状态限定可选项；
  - **涂装（`UserSkins/`）**：除缺失纹理校验与 `.tga`↔`.dds` 修复外，支持 `set_tex.param` 与 `from` 载具名回退解析、DDS 缺失 Mipmap 诊断、未引用孤儿纹理清理，以及通用语法校验后的原始 `.blk` 读写；
  - **音效（`sound/mod/`）**：解析 `.bank` 头部 FMOD 格式版本并与游戏本体 `masterbank.bank` 比对兼容性；已启用音效包在当前播放集内按优先级队列解析，同名 `.bank` 由高优先级包胜出部署至 `sound/mod/`，所有冲突输出为结构化 `BankConflict` 并检测跨包 `.bank`/`.assets.bank` 配对错配；标注 `masterbank` 高风险覆写与语言/国家后缀标签，每个 `.bank` 具备真实 `SoundDomainTag` 音频域归属，单条开关自动联动同包内成对 `.bank`/`.assets.bank`，支持按音频域一键批量启停并在单次对账中落盘；
  - **炮镜（`UserSights/`）**：支持常用参数无损修补（`fontSizeMult`、`lineSizeMult`、`crosshairColor`、`crosshairLightColor`、中心线、遮罩）与原始 `.blk` 编辑、多炮镜同名目标冲突检测及多 UID `UserSights` 同步部署；按需异步加载扩展 `wingman-blk::SightGeometry`（含 `ballistics`、`rangefinder*`、`radial`，单调请求代次防乱序），供原生 GPUI Canvas 以批处理 GPU 路径与视口裁剪渲染 `384×260px` 准星预览及支持缩放与归零预览的全窗口交互式准星灯箱；
  - **机库（单选互斥）**：支持 `adopt_existing_hangars` 纳管 `<WT_ROOT>` 已有自定义机库、缺失资产/`imports` 校验、`dof`/`env`/`weather` 无损参数微调与原始 `.blk` 编辑；每个播放集仅允许激活 **1 个机库**（受《战争雷霆》单一 `hangarBlk` 约束）；部署时将 `<hangar>.blk`、可选伴生任务 `.blk` 与 `content/pkg_local/` 资产按部署账本落盘至 `<WT_ROOT>/` 并无损写入 `config.blk` 顶层 `hangarBlk:t="<hangar>.blk"`；停用或回滚至纯净模式时，完整清理账本登记的机库文件并移除 `config.blk` 中的 `hangarBlk`；
  - **任务 / 试车场（多选启用）**：自动读取 `usr_*.csv` 本地化标题，校验缺失资产与 `imports` 子 `.blk`，支持一键无损替换玩家载具与原始 `.blk` 编辑；单个播放集可同时启用多个自定义任务/试车场，按部署账本部署至 `<WT_ROOT>/UserMissions/`（`*.blk` + `usr_*.csv`）及可选 `<WT_ROOT>/content/`，停用或切换纯净模式时精准清理账本记录，绝不触碰玩家自建私有任务。

### 5.3 CSV 直编工作区与范式 A 无损文本引擎（`wingman-loc`）

直接修改游戏目录 `lang/*.csv` 在大版本更新后容易导致新载具、新 UI 词条回退为原始键名。`wingman-loc` 采用「**界面直编 CSV + 底层按播放集存增量工作区 + 范式 A `localization.blk` 无损挂载**」架构：

```mermaid
flowchart LR
    Base["官方 <WT_ROOT>/lang/*.csv (只读基准)"] --> Editor["CSV 直编工作台 + 跨文件模糊搜索"]
    Pack["导入文本包 (范式 A/B/C/D / 单 CSV)"] --> Diff["三方 Diff (基底 vs 当前工作区 vs 导入包)"]
    Diff -- "用户选择冲突胜出方并应用" --> Ws["播放集增量工作区 (<data_root>/loc_workspaces/<playset_id>.json)"]
    Editor -- "行内直编 / 收藏 / 单条还原 / 按来源撤回 / 全局还原" --> Ws
    Ws -- "仅提取纯净键值对编译为标准分号 CSV" --> Mount["写入 lang/wt_wingman/<playset_id>/ 并无损挂载至 localization.blk"]
```

- **按播放集隔离的增量工作区、收藏与来源追踪（零游戏污染）**：每个播放集在数据根目录独占 `<data_root>/loc_workspaces/<playset_id>.json`（不再在 `library/` 下建立自定义文本子目录），存储修改过的 `(target_csv, key, language) -> (value, source_id)`、来源批次元数据（`手动编辑` 或导入包批次）以及用户收藏的 `(target_csv, key)` 词条集合，支持单条还原默认、按来源整批撤回与全局还原默认（全局还原保留收藏清单）。**来源与收藏元数据仅留在受管数据根目录，绝不写入任何游戏 CSV 或 `localization.blk`**；老版本 `library/loc_overlays/` 与 `library/loc_workspaces/` 会在加载时自动无损迁移并清理空目录。
- **范式 A（`localization.blk` 原生模块化挂载）**：部署时将当前播放集工作区导出为标准纯净战雷分号 CSV（`<ID|readonly|noverify>;<Language>...`）写入 `<WT_ROOT>/lang/wt_wingman/<playset_id>/`，并在 `<WT_ROOT>/lang/localization.blk` 的 `locTable` 末尾无损登记；官方 `lang/*.csv` 全程只读不受改写，切回纯净模式或全局还原时完整卸载挂载项并清理生成文件。
- **零卡顿跨文件模糊搜索与导入三方 Diff 引擎**：基于不可变 `Arc<LocBaseCatalog>` 与轻量句柄索引在后台线程执行零分配模糊匹配，UI 仅按视口惰性物化可见行；导入社区包（范式 A / B / C / D）时自动跳过任务专用 `usr_*.csv`，并与官方基底及当前播放集做三方差分，将结果清晰划分为新增覆写、冲突项与新增键，供用户审查决策后原子合入（大包 Diff 退出时在后台线程释放内存，保持零卡顿）。
- **严格字符与编码保真、编辑校验与工作区导出**：流式支持 UTF-8、UTF-8 BOM、GB18030 回退、`\r\n` / `\n` / 独立 `\r` 与含分号/换行的双引号字段，**严格原样保留制表符 `\t` 与零宽空格 `U+200B`**；提供 `<color>` 标签与占位符（`{var}`/`%s`/`%d`）校验、基于 `LocBaseFingerprint` 的 `lang/` 基底过期检测、`locTableFull` 诊断告警、跨语言列复制及范式 A 独立文本包导出。

### 5.4 双域持久化、默认资源库路径与启动自愈（`wingman-config`）

- **默认落盘于程序安装目录**：受管备份/资源库目录默认位于程序安装目录下（如 `<exe_dir>/WT-Wingman-Data` 或 `<exe_dir>/data`，内部组织 `library/{skins,sounds,sights,hangars,missions}`、`previews/{skins,sounds,sights,hangars,missions}`、`loc_workspaces/` 与 `backups/`），可在设置页自定义或通过 `--data-dir` / `WT_WINGMAN_DATA_DIR` 覆盖；若安装目录不可写则自动安全回退至用户本地数据目录，Debug 构建使用隔离目录避免污染正式数据。
- **可同步域（`SyncableConfig`, `settings.toml`）**：界面语言、部署策略（`AutoHardlink` / `AlwaysCopy`）、播放集（Playset）定义（支持新建、复制、删除，含单选机库、多选任务与其余受管资源启停）、音效优先级与禁用 `.bank` 覆写、以及文本覆写排序。
- **本机环境域（`LocalMachineConfig`, `local.toml`）**：已探测与选定的《战争雷霆》安装路径、多账号 UID 同步目录（`extra_user_sights_dirs`）、备份/资源库目录、窗口几何尺寸与本机环境状态。
- **备份、诊断与完整性校验**：支持将配置与播放集文本工作区打包导出/导入 `.zip`、导出脱敏诊断包 `.zip`（剥离用户敏感路径与账号标识），并在跨卷复制与应用更新流程中提供 SHA-256 完整性校验。
- **资源库索引与部署账本**：仅持久化可从真实文件提取的元数据（Mod 清单、载具 ID、`.bank` 清单与音频域、炮镜作用域、本地化范式、机库入口 `.blk`/伴生任务与自定义 `content/` 标记、任务 `.blk`/`usr_*.csv`/自定义 `content/` 标记及部署账本），以及位于游戏目录之外的可选预览引用（`preview_image`、`preview_dimensions`）与用户显式录入的可选标注（`favorite`、`tags`、`source_url`，未设置时省略不序列化，绝不编造），经由 `.tmp -> sync_all -> rename` 原子写入；配置文件损坏时自动隔离为 `.broken-<unix>` 并从 `.bak` 恢复，通过 `StoreNotice` 清晰提示。
