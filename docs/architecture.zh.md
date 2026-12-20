# 系统架构设计

[English](architecture.md) | 中文

战雷小帮手（WT-Wingman）是一款基于 **Rust** 与 **GPUI（`gpui-material`）** 原生构建的《战争雷霆》桌面辅助软件。当前聚焦 **Windows** 平台，并在底层保留跨平台抽象边界，以便后续扩展 macOS 与 Linux 支持。

架构设计的核心目标为：**强模块化、编译期单向依赖约束、游戏文件绝对无损安全，以及易于增量演进**。任何单个 UI 页面、压缩包解析器、部署策略、`.blk` 处理器或文本覆写编译阶段均可独立测试、替换与升级。

<a id="core-architectural-principles"></a>

## 1. 核心架构原则

1. **严格用户态文件级边界（零反作弊风险）**：WT-Wingman 始终以普通用户权限运行，仅操作《战争雷霆》官方公开支持的文件级自定义目录与开关（`UserSkins/`、`sound/mod/`、现代按账号 UID 的 `<Documents>\My Games\WarThunder\Saves\<UID>\production\UserSights` 与旧版 `<WT_ROOT>/UserSights/`、`lang/` 下的 `localization.blk` / `*.csv` 及 `config.blk` 公开字段）。严禁请求无必要提权、严禁读写游戏进程内存、严禁 DLL 注入或任何 Hook 机制。
2. **后端无头化（Headless Core）**：全部 `.blk` 解析、压缩包校验、Mod 资源库索引、语音包冲突解析、文本 CSV 编译与游戏目录部署逻辑均沉淀在零 UI 依赖的底层 Crate 中；UI 层仅为只读状态投影与命令派发器。
3. **UI 垂直功能切片（Feature-Sliced UI）**：严禁全局“上帝视图 / 上帝状态 / 全局弹窗大枚举”。每个业务页面（`overview`、`skins`、`sounds`、`sights`、`localization`、`settings`）独占自身 GPUI `Entity`、局部搜索/草稿状态、滚动句柄与作用域内 `SideSheet` / 确认框。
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
                ModSounds["feature::sounds"]
                ModSights["feature::sights"]
                ModLoc["feature::localization"]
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
        LibFiles["library/{skins, sounds, sights, loc_overlays, loc_base}/ | backups/"]
        MetaDb["settings.toml | local.toml | library & ledger"]
    end

    subgraph GameRoot["《战争雷霆》受控自定义表面 (仅限官方白名单路径)"]
        ConfigBlk["<WT_ROOT>/config.blk (+ config.blk.wt-wingman.bak)"]
        UserSkins["<WT_ROOT>/UserSkins/"]
        SoundMod["<WT_ROOT>/sound/mod/"]
        UserSights["UserSights (Saves/<UID>/production/UserSights + 旧版 <WT_ROOT>/UserSights)"]
        LangDir["<WT_ROOT>/lang/ (localization.blk 挂载 + *.csv)"]
    end

    Cfg <--> MetaDb
    Mods <--> LibFiles
    Loc <--> LibFiles
    Game -- "无损局部修改" --> ConfigBlk
    Mods -- "硬链接 / 联接 / 校验复制" --> UserSkins
    Mods -- "优先级解析部署 .bank" --> SoundMod
    Mods -- "按 UID / 载具目标部署 .blk" --> UserSights
    Loc -- "localization.blk 挂载 / 原子 CSV 写入" --> LangDir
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
| `wingman-blk` | lib | 无损/保区间《战争雷霆》`.blk` 词法与语法解析器、UTF-8/BOM/GB18030 解码与二进制 `.blk` 检测、局部修补器（`config.blk`、`localization.blk`）、语义分类器（区分涂装、炮镜、本地化配置、机库、任务/试驾）及炮镜几何解析器（`drawLines`、`drawCircles`、`drawTexts`、`drawQuads`、`crosshair_hor_ranges`） | 纯 Rust 实现，零 OS / 网络 / UI 依赖；完整保留无关块的注释与排版 |
| `wingman-config` | lib | 双域配置模型（`SyncableConfig` / `LocalMachineConfig`）、**播放集（Playset）** 模型（含内置虚拟 `Vanilla / 纯净模式` 与多套自定义播放集 CRUD）、仅含真实提取元数据的 Mod 资源库索引与部署账本、原子落盘与 `.bak` 自愈 | 不依赖 UI 或游戏进程；默认将备份/资源库落于程序安装目录下（可由设置、`--data-dir` 或环境变量覆盖） |
| `wingman-sys` | lib | 操作系统原生抽象（优先交付 Windows，保留 macOS/Linux Trait 边界）：NTFS 硬链接与目录联接、同卷判断、运行进程检测（`aces.exe` / `aces-min-cpu.exe` / `aces-be.exe`）、资源管理器定位/外部打开、程序目录可写探测与单实例锁 | 屏蔽平台细节，提供可 Mock 的无头测试后端 |
| `wingman-game` | lib | 多源《战争雷霆》安装目录探测（Steam `libraryfolders.vdf` + App `236390`、Gaijin 独立版注册表与 `%LOCALAPPDATA%\WarThunder`、Epic Games 清单、常见磁盘路径、手动选择）、版本读取（`content/pkg_main.ver` / `warthunder.yup` / PE 版本）、现代按账号 UID 与旧版 `UserSights` 路径探测、带改前备份与只读检测的 `config.blk` 开关管理（`enable_mod`、`testLocalization`） | 严格路径白名单边界：绝不读写已校验自定义表面之外的任何游戏文件 |
| `wingman-mods` | lib | 领域模型、基于内容的资源嗅探器（`wingman-mods::sniff`）与多格式安全摄取（`.zip` / `.rar` / `.7z` / 原始文件夹 / 独立 `.blk`·`.csv`·`.bank` + 单层嵌套压缩包探测）、可执行文件过滤/拦截（`.exe`/`.dll`）、语义消歧与多变体选择、语音包 `.bank` 冲突检测与优先级分层、双路径炮镜部署、事务化播放集对账与纯净模式回滚 | 仅针对注入的根目录执行纯领域与文件系统操作，可在临时模拟游戏目录上 100% 无头测试 |
| `wingman-loc` | lib | 流式分号分隔 CSV 读写器（UTF-8 / BOM / GB18030、`\r\n`/`\n`/`\r`、原样保留 `\t` 与 `U+200B`）、**范式 A 原生 `localization.blk` 模块化叠加挂载**（不覆写官方 CSV）与全量表差分/编译管线、多变体 CSV 域推断、`pack.json` 文本包解析与 `usr_*.csv` 任务文本过滤 | 永不破坏官方原始 CSV 与基底快照；确定性输出并附带结构化诊断 |
| `wingman-core` | lib | 单写者 `AppCoordinator` / `WingmanCore`、强类型 `AppCommand` 调度、仅含真实数据的分域 `AppSnapshot` 发布、播放集创建/删除/切换、后台嗅探导入与部署对账、配置备份导出与诊断脱敏 | **严禁依赖任何 GPUI / `gpui-material` Crate**；支持 100% 无头集成测试 |
| `wingman-ui-kit` | lib | 基于 `gpui-material` 的设计系统薄层：动态主题投影、分段容器与主控胶囊复合件、虚拟列表/网格辅助、原生 2D DDS/图片缩略图解码预览、原生 GPUI Canvas 炮镜准星渲染器 | 隔离上游 `gpui-material` API 演进；**不含任何业务领域状态** |
| `wingman-app` | bin | 桌面组合根与垂直功能切片 UI（`shell/` + `features/{overview,skins,sounds,sights,localization,settings}/`）、Tokio ↔ GPUI 桥接与全局拖放导入流 | 各 `feature` 模块**禁止互相 import 内部实现**，统一经由 `AppCommand` / `UiStore` / `ShellHandle` 通信 |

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
│   ├── drop_overlay.rs      # 全局拖放导入浮层与智能导入确认抽屉
│   ├── crash_notice.rs      # 一次性「上次意外退出」提示横幅
│   └── update_dialog.rs     # 应用内更新弹窗（CHANGELOG 展示与 SHA-256 校验安装）
└── features/                # 各功能域完全自治，零交叉依赖
    ├── overview/            # 首页状态、播放集下拉菜单（含纯净模式）、config.blk 摘要、分类汇总
    ├── skins/               # 虚拟化涂装网格/列表、筛选、SkinDetailSheet（2D 纹理预览）
    ├── sounds/              # 优先级列表、冲突横幅、SoundDetailSheet、生效映射抽屉
    ├── sights/              # 作用域筛选列表、SightDetailSheet（Canvas 准星预览 + .blk）
    ├── localization/        # 覆写包管理、击杀提示快捷表单、全部词条虚拟表、重编译
    └── settings/            # 游戏目录探测与选择、备份/资源库目录、部署策略、界面语言
```

### UI 解耦红线

1. **分域只读快照（Sliced Snapshot Projection）**：`AppSnapshot` 按业务域拆分为独立 `Arc` 子树并附带单调 `Revision`，所有字段严格源自真实游戏/压缩包文件，严禁构造假数据：
   - `overview: Arc<OverviewSlice>`（当前游戏目录、客户端来源、版本、运行态、`config.blk` 开关、当前激活播放集/纯净模式、磁盘统计）
   - `skins: Arc<SkinsSlice>`（涂装索引、载具 ID、缺失纹理告警、计数）
   - `sounds: Arc<SoundsSlice>`（当前播放集按优先级排序的语音包、`.bank` 域标签、冲突图、最终生效文件映射）
   - `sights: Arc<SightsSlice>`（炮镜索引、目标作用域、检测到的 UID / 旧版 `UserSights` 路径）
   - `localization: Arc<LocalizationSlice>`（`lang/` 与 `localization.blk` 健康度、有序覆写包列表、范式与编译/Rebase 诊断）
   - `settings: Arc<SettingsSlice>`（游戏目录列表、备份/资源库目录、部署策略、语言与启动恢复 `StoreNotice`）
2. **局部状态私有化**：输入框、搜索词、筛选芯片、滚动句柄与未保存表单草稿全部归属各自 `Feature` 的 GPUI `Entity`。
3. **宿主化浮层（消灭全局 `ActiveModal`）**：`AppShell` 仅提供 `ShellHandle::open_sheet(...)` 与 `ShellHandle::confirm(...)`，功能切片提交自包含视图 Entity，增删面板无需改动全局枚举。

<a id="core-backend-subsystems"></a>

## 5. 核心后端子系统架构

### 5.1 多源游戏探测、双路径 `UserSights` 与 `config.blk` 安全保护（`wingman-blk` & `wingman-game`）

- **多源客户端自动探测**：`wingman-game` 按优先级合并并规范化去重以下来源，并校验真实根目录标志（`config.blk`、`aces.exe` / `win64/aces.exe` 等）与游戏版本（`content/pkg_main.ver` → `warthunder.yup` → PE `FileVersion`）：
  1. **Steam**：读取 `HKCU` / `HKLM` 注册表、Steam Uninstall（`Steam App 236390`）、`steamapps/libraryfolders.vdf` 与 `appmanifest_236390.acf`；
  2. **Gaijin 独立版**：读取 Windows Uninstall 与 `Software\Gaijin\WarThunder` 注册表项及 `%LOCALAPPDATA%\WarThunder`；
  3. **Epic Games**：解析 `%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests\*.item` 清单；
  4. **常见磁盘路径扫描**与**用户手动选择**（支持多客户端登记并激活单一目标）。
- **现代按账号 UID 与旧版 `UserSights` 双路径**：现代版《战争雷霆》按玩家账号 UID 将自定义炮镜存放在 `<Documents>\My Games\WarThunder\Saves\<UID>\production\UserSights`（兼容 Windows 重定向「文档」目录），同时保留对旧版 `<WT_ROOT>/UserSights/` 的探测与兼容部署。
- **无损 `.blk` 修补与安全写入**：`wingman-blk` 采用保留源码区间的解析与局部替换策略，支持 UTF-8 / BOM / GB18030 解码与二进制 `.blk` 识别；修改 `sound { enable_mod:b=yes }`、`debug { testLocalization:b=yes }` 或 `localization.blk` 时完整保留玩家原有注释、画质配置与无关块。每次写入 `config.blk` 前，`wingman-game` 强制检查游戏进程（`aces.exe`、`aces-min-cpu.exe`、`aces-be.exe`）未运行、检测只读属性（遇到只读时明确报错提示，绝不静默强改）、先备份 `config.blk.wt-wingman.bak`，再经由 `tempfile -> sync_all -> atomic rename` 落盘。

### 5.2 基于内容的资源嗅探、安全摄取与播放集部署（`wingman-mods`）

- **多格式压缩包与原始载荷摄取**：不盲信扩展名，基于魔数（Magic Bytes）识别并支持：
  - `.zip`：文件名按 `UTF-8 bit 11 → Info-ZIP Unicode 扩展字段（0x7075）→ 严格 UTF-8 → GB18030` 逐级回退解码，兼容中文压缩包；
  - `.rar`：基于 `unrar` 同时支持 **RAR4 Solid** 与 **RAR5**；
  - `.7z`：基于 `sevenz-rust2` 原生解码；
  - **原始文件夹**与**独立单文件**（`.blk` / `.csv` / `.bank`）；
  - **单层嵌套压缩包探测（最大深度 1）**：当外层压缩包无直接 Mod 载荷但仅包含单个内层 `.zip`/`.rar`/`.7z`（可附带 README/预览图）时，自动穿透 1 层完成嗅探与导入。
- **安全护栏与可执行文件拦截**：解压前强制执行路径规范化校验（拒绝 `..`、绝对路径、盘符前缀、Windows 保留设备名与符号链接逃逸）、条目数上限与解压总字节预算；严格过滤/拦截可执行文件（`.exe` / `.dll` 及脚本/安装包）——混入有效 Mod 的安装器予以剥离并附带告警，纯可执行文件包直接拒绝导入。
- **语义 `.blk` / `.csv` 消歧与多变体选择（`wingman-mods::sniff`）**：
  - 结合 `wingman-blk` 与 `wingman-loc` 语义分类，按优先级精确区分语音包（`.bank`）、涂装（含 `replace_tex`/`set_tex` 的 `.blk` + `.dds`/`.tga`，并校验缺失纹理或缺失 `.blk`）、炮镜（`crosshair*`/`drawLines`/`drawQuads`/`matchExpClass`）与本地化文本；主动识别并排除**机库（Hangar）**、**自定义任务/试驾（Mission & `usr_*.csv`）**，防止误判入库；
  - 面对**多变体载荷**（如分目录存放的多版本同名 `.bank`、包含多款载具目录的涂装合集、含多套可选文件的自定义文本 CSV），自动拆分为可选的 `ImportVariant` 交由用户选择，绝不静默互相覆盖。
- **播放集（Playset）事务化部署、账本与 `.bank` 优先级分层**：
  - 托管资源默认按类型存入游戏目录外的受管库；内置虚拟态 **`Vanilla / 纯净模式`**（`active_playset_id = None`）与多个命名 **播放集（Playset）** 统一驱动部署对账（`reconcile_playset`）；
  - 切换播放集或进入纯净模式时，**仅清理部署账本登记的路径**（并安全卸载 WT-Wingman 写入的 `localization.blk` 条目），绝不误删游戏本体或玩家未纳管的私有文件；
  - 同卷默认优先使用 NTFS 硬链接/目录联接实现零空间冗余与毫秒级启停，跨卷或配置为始终复制时回退至 SHA-256 校验复制；
  - 已启用语音包在当前播放集内按优先级队列解析，同名 `.bank` 由高优先级包胜出部署至 `sound/mod/`，所有冲突输出为结构化 `BankConflict` 透明呈现。

### 5.3 双范式自定义文本引擎（`wingman-loc`）

直接手改游戏 `lang/*.csv` 在大版本更新后必然导致新载具、新 UI 词条回退为原始键名。`wingman-loc` 同时支持**范式 A 原生 `localization.blk` 模块化挂载**与**全量 CSV 差分/编译管线**：

```mermaid
flowchart LR
    Src["社区/自定义文本包 (范式 A/B/C/D)"] --> Detect["语义识别与任务 usr_*.csv 过滤"]
    Detect -- "范式 A: 原生模块化挂载 (优先)" --> Mount["写入 lang/wt_wingman/*.csv 并无损追加 localization.blk locTable"]
    Detect -- "范式 B/C/D: 差分提取与声明式编译" --> Base["官方基底 lang/*.csv (只读快照)"]
    Base --> Compile["有序 Overlay 编译 + 编码/字符保真校验"]
    Compile -- "通过" --> Commit["原子写入或模块化挂载至 <WT_ROOT>/lang/"]
    Compile -- "诊断" --> Report["输出结构化 Rebase / 孤儿键 / 冲突报告"]
```

- **范式 A（`localization.blk` 原生模块化挂载）**：解析并维护 `<WT_ROOT>/lang/localization.blk` 中的 `locTable` 自定义 CSV 条目（如 `file:t="%lang/wt_wingman/..."`），在不修改或覆盖官方 `lang/*.csv` 的前提下直接叠加自定义文本；停用或切换至纯净模式时仅卸载本工具挂载的条目，天然免疫大版本新增词条丢失。
- **全量 CSV 差分、多变体与重编译（范式 B / C / D）**：支持将社区全量 `menu.csv` / `units.csv` 与官方基底做差转为声明式覆写包，识别多变体非标准 CSV 并根据键名模式（`*_shop`、`*_0`、`*_1`）推断目标域，兼容 `pack.json` 文本包，同时过滤任务/试驾 `usr_*.csv`；游戏更新后一键刷新基底并重编译，结构化列出上游变更或孤儿键。
- **严格字符与编码保真**：流式支持 UTF-8、UTF-8 BOM、GB18030 回退、`\r\n` / `\n` / 独立 `\r` 与含分号/换行的双引号字段，并**严格原样保留制表符 `\t` 与零宽空格 `U+200B`**，确保中文社区文本包的防折行与排版控制不被破坏。

### 5.4 双域持久化、默认资源库路径与启动自愈（`wingman-config`）

- **默认落盘于程序安装目录**：受管备份/资源库目录默认位于程序安装目录下（如 `<exe_dir>/WT-Wingman-Data` 或 `<exe_dir>/data`，内部组织 `library/{skins,sounds,sights,loc_overlays,loc_base}` 与 `backups/`），可在设置页自定义或通过 `--data-dir` / `WT_WINGMAN_DATA_DIR` 覆盖；若安装目录不可写则自动安全回退至用户本地数据目录，Debug 构建使用隔离目录避免污染正式数据。
- **可同步域（`SyncableConfig`, `settings.toml`）**：界面语言、部署策略（`AutoHardlink` / `AlwaysCopy`）、播放集（Playset）定义、语音包优先级与文本覆写排序。
- **本机环境域（`LocalMachineConfig`, `local.toml`）**：已探测与选定的《战争雷霆》安装路径、备份/资源库目录、窗口几何尺寸与本机环境状态。
- **资源库索引与部署账本**：仅持久化可从真实文件提取的元数据（Mod 清单、载具 ID、`.bank` 清单、炮镜作用域、本地化范式与部署账本），经由 `.tmp -> sync_all -> rename` 原子写入；配置文件损坏时自动隔离为 `.broken-<unix>` 并从 `.bak` 恢复，通过 `StoreNotice` 清晰提示。
