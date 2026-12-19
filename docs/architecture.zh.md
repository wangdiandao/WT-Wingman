# 系统架构设计

[English](architecture.md) | 中文

战雷小帮手（WT-Wingman）是一款基于 **Rust** 与 **GPUI（`gpui-material`）** 原生构建的《战争雷霆》桌面辅助软件。当前聚焦 **Windows** 平台，并在底层保留跨平台抽象边界，以便后续扩展 macOS 与 Linux 支持。

架构设计的核心目标为：**强模块化、编译期单向依赖约束、游戏文件绝对无损安全，以及易于增量演进**。任何单个 UI 页面、压缩包解析器、部署策略、`.blk` 处理器或文本覆写编译阶段均可独立测试、替换与升级。

<a id="core-architectural-principles"></a>

## 1. 核心架构原则

1. **严格用户态文件级边界（零反作弊风险）**：WT-Wingman 始终以普通用户权限运行，仅操作《战争雷霆》官方公开支持的文件级自定义目录与开关（`UserSkins/`、`sound/mod/`、`UserSights/`、`lang/` 与 `config.blk` 公开字段）。严禁请求无必要提权、严禁读写游戏进程内存、严禁 DLL 注入或任何 Hook 机制。
2. **后端无头化（Headless Core）**：全部 `.blk` 解析、压缩包校验、Mod 资源库索引、语音包冲突解析、文本 CSV 编译与游戏目录部署逻辑均沉淀在零 UI 依赖的底层 Crate 中；UI 层仅为只读状态投影与命令派发器。
3. **UI 垂直功能切片（Feature-Sliced UI）**：严禁全局“上帝视图 / 上帝状态 / 全局弹窗大枚举”。每个业务页面（`overview`、`skins`、`sounds`、`sights`、`localization`、`settings`）独占自身 GPUI `Entity`、局部搜索/草稿状态、滚动句柄与作用域内 `SideSheet` / 确认框。
4. **编译期单向依赖 DAG**：通过 Cargo Workspace 严格约束依赖方向，阻断循环依赖与 UI 状态向领域层倒灌。
5. **单写者 CQRS + 分域切片投影**：全部写操作经由强类型 `AppCommand` 串行提交至 `AppCoordinator`；读路径无锁访问按业务域拆分的 `ArcSwap<AppSnapshot>` 切片并附带独立单调版本号（`Revision`），确保单域变更只触发订阅视图重绘。
6. **独立受管资源库 + 事务化部署**：原始 Mod 资产统一托管在游戏目录之外的独立资源库中；向游戏目录部署时通过部署账本、原子落盘、修改前备份与失败回滚机制保证启用、停用与方案集切换绝不破坏玩家原有文件。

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
            Mods["ModLibrary & Deployer (wingman-mods)"]
            Loc["LocalizationCompiler (wingman-loc)"]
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

    subgraph LibRoot["受管资源库目录 (位于游戏目录之外)"]
        LibFiles["skins/ | sounds/ | sights/ | loc_overlays/ | loc_base/ | backups/"]
        MetaDb["settings.toml | local.toml | library.db"]
    end

    subgraph GameRoot["《战争雷霆》安装目录 (<WT_ROOT>，仅限受控子路径)"]
        ConfigBlk["config.blk (+ config.blk.wt-wingman.bak)"]
        UserSkins["UserSkins/"]
        SoundMod["sound/mod/"]
        UserSights["UserSights/"]
        LangDir["lang/*.csv"]
    end

    Cfg <--> MetaDb
    Mods <--> LibFiles
    Loc <--> LibFiles
    Game -- "无损局部修改" --> ConfigBlk
    Mods -- "硬链接 / 联接 / 校验复制" --> UserSkins
    Mods -- "优先级解析部署 .bank" --> SoundMod
    Mods -- "按载具目标部署 .blk" --> UserSights
    Loc -- "原子写入编译后 CSV" --> LangDir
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
| `wingman-blk` | lib | 无损/保格式《战争雷霆》`.blk` 文本词法与语法解析器、局部修补器（`config.blk`）、涂装纹理清单解析器及炮镜几何元素解析器（`drawLines`、`drawCircles`、`drawTexts`、`crosshair_hor_ranges`） | 纯 Rust 实现，零 OS / 网络 / UI 依赖；完整保留无关块的注释与排版 |
| `wingman-config` | lib | 双域配置模型（`SyncableConfig` / `LocalMachineConfig`）、Schema 版本向前迁移、SQLite 元数据库（`library.db`：Mod 目录索引、标签、载具映射、方案集与部署账本）、原子落盘 | 不依赖 UI 或游戏进程；统一收口数据目录策略（`--data-dir`、`.portable`、Debug/Release 隔离） |
| `wingman-sys` | lib | 操作系统原生抽象（优先交付 Windows，保留 macOS/Linux Trait 边界）：NTFS 硬链接与目录联接、同卷判断、运行进程检测（`aces.exe`）、资源管理器定位/外部打开、单实例锁 | 屏蔽平台细节，提供可 Mock 的无头测试后端 |
| `wingman-game` | lib | 《战争雷霆》安装目录探测（Steam `libraryfolders.vdf`、Gaijin 启动器注册表、手动目录校验）、游戏版本读取（`content/pkg_main.ver` 等）、带改前备份与只读检测的 `config.blk` 开关管理（`enable_mod`、`testLocalization`） | 严格路径白名单边界：绝不读写已校验 `<WT_ROOT>` 自定义表面之外的任何游戏文件 |
| `wingman-mods` | lib | 领域模型、压缩包智能识别与安全解压（`.zip` / `.7z` / `.rar`，防 Zip-Slip、符号链接逃逸与解压炸弹）、`UserSkins` 纳管与缺图校验、语音包 `.bank` 冲突检测与优先级分层解析、炮镜载具绑定、事务化硬链接/复制部署与纯净模式回滚 | 仅针对注入的根目录执行纯领域与文件系统操作，可在临时模拟游戏目录上 100% 无头测试 |
| `wingman-loc` | lib | 流式分号分隔 UTF-8/BOM `lang/*.csv` 读写器、声明式自定义文本覆写模型（击杀提示预设 + 键值对补丁）、有序覆写编译器、大版本更新后基底刷新与差分 Rebase 引擎、社区全量 CSV 转覆写包提取器 | 永不破坏原始基底快照；纯函数式确定性编译并输出结构化诊断 |
| `wingman-core` | lib | 单写者 `AppCoordinator`、强类型 `AppCommand` 调度、分域 `AppSnapshot` 发布、方案集切换、支持取消的后台导入与扫描任务、配置备份导出、诊断脱敏与应用内 SHA-256 校验更新 | **严禁依赖任何 GPUI / `gpui-material` Crate**；支持 100% 无头集成测试 |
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
    ├── overview/            # 游戏状态、纯净模式主控、config.blk 摘要、方案集切换
    ├── skins/               # 虚拟化涂装网格/列表、筛选、SkinDetailSheet（2D 纹理预览）
    ├── sounds/              # 优先级列表、冲突横幅、SoundDetailSheet、生效映射抽屉
    ├── sights/              # 作用域筛选列表、SightDetailSheet（Canvas 准星预览 + .blk）
    ├── localization/        # 覆写包管理、击杀提示快捷表单、全部词条虚拟表、一键重编译
    └── settings/            # 游戏与资源库、外观与密度、数据与维护、关于
```

### UI 解耦红线

1. **分域只读快照（Sliced Snapshot Projection）**：`AppSnapshot` 按业务域拆分为独立 `Arc` 子树并附带单调 `Revision`：
   - `overview: Arc<OverviewSlice>`（当前游戏目录、版本、运行态、`config.blk` 开关、纯净模式/方案集、磁盘统计）
   - `skins: Arc<SkinsSlice>`（涂装索引、缺失纹理告警、计数）
   - `sounds: Arc<SoundsSlice>`（按优先级排序的语音包、`.bank` 冲突图、最终生效文件映射）
   - `sights: Arc<SightsSlice>`（炮镜索引、载具与通用绑定）
   - `localization: Arc<LocalizationSlice>`（基底 `lang/` 健康度、有序覆写包列表、编译结果与 Rebase 诊断）
   - `settings: Arc<SettingsSlice>`（`SyncableConfig` + `LocalMachineConfig` + 启动恢复 `StoreNotice`）
2. **局部状态私有化**：输入框、搜索词、筛选芯片、滚动句柄与未保存表单草稿全部归属各自 `Feature` 的 GPUI `Entity`。
3. **宿主化浮层（消灭全局 `ActiveModal`）**：`AppShell` 仅提供 `ShellHandle::open_sheet(...)` 与 `ShellHandle::confirm(...)`，功能切片提交自包含视图 Entity，增删面板无需改动全局枚举。

<a id="core-backend-subsystems"></a>

## 5. 核心后端子系统架构

### 5.1 无损 `.blk` 修补与 `config.blk` 安全保护（`wingman-blk` & `wingman-game`）

- 《战争雷霆》客户端与启动器会在退出时读写 `config.blk`。`wingman-blk` 采用保留源码区间的解析与局部替换策略：修改 `sound { enable_mod:b=yes }` 或 `debug { testLocalization:b=yes }` 时仅变更目标键（或在缺失时规范补全目标块），完整保留玩家原有注释、画质配置与自定义项。
- 每次写入 `config.blk` 前，`wingman-game` 强制检查 `aces.exe` 未运行、检查只读属性（遇到只读文件时给出明确提示与用户确认，绝不静默强改）、将旧文件备份为 `config.blk.wt-wingman.bak`，并通过同目录 `tempfile -> sync_all -> atomic rename` 落盘。

### 5.2 受管资源库、部署账本与语音包 `.bank` 冲突解析（`wingman-mods`）

- **部署账本（`library.db`）**：WT-Wingman 在数据库中记录每一条由本工具部署到 `<WT_ROOT>/{UserSkins,sound/mod,UserSights,lang}` 的路径与校验元数据。停用 Mod 或切换至**纯净模式**时，**仅清理账本登记的路径**（或用户明确纳管的项），确保绝不误删游戏本体文件或玩家未纳管的私有文件。
- **同盘硬链接/目录联接 + 跨盘校验复制**：在 NTFS 同卷下默认优先使用硬链接/目录联接实现零空间冗余与毫秒级启停；跨盘或用户显式选择复制策略时回退至校验复制。
- **语音包优先级分层**：已启用的语音包组成有序优先级队列。对所有启用包提供的 `.bank`（结合单包内细粒度排除项），同名 `.bank` 由高优先级包胜出部署至 `sound/mod/`；所有冲突计算为结构化 `BankConflict` 透明呈现，拒绝静默覆盖。
- **安全压缩包摄取**：解压阶段强制执行规范化路径校验（拒绝 `..`、绝对路径、盘符前缀与符号链接）、文件总数上限与解压总字节预算，防御 Zip-Slip 与解压炸弹。

### 5.3 声明式自定义文本覆写编译管线（`wingman-loc`）

直接手改游戏 `lang/*.csv` 在大版本更新后必然导致新载具、新 UI 词条回退为原始键名。WT-Wingman 将自定义文本建模为**不可变声明式编译管线**：

```mermaid
flowchart LR
    Base["官方基底 lang/*.csv (只读快照)"] --> O1["Overlay 1: 社区文本包 (差分覆写)"]
    O1 --> O2["Overlay 2: 载具/武器自定义重命名"]
    O2 --> O3["Overlay 3: 击杀与命中提示预设"]
    O3 --> Val["校验 UTF-8、分号转义与键名有效性"]
    Val -- "通过" --> Commit["原子写入 <WT_ROOT>/lang/*.csv"]
    Val -- "诊断" --> Report["输出结构化 Rebase / 孤儿键报告"]
```

- **CSV 严格保真**：严格遵循《战争雷霆》分号（`;`）分隔格式、列头顺序、双引号转义与 UTF-8 编码，完整保留全部语言列（`English`、`Chinese` 等）。
- **大版本更新一键重编译（Rebase）**：游戏更新并刷新官方 `lang/*.csv` 后，一键更新基底快照并重编译全部已启用覆写包——游戏新增词条完整保留，上游已废弃的旧键以结构化诊断列出而不会破坏整张词条表。

### 5.4 双域持久化与启动自愈（`wingman-config`）

- **可同步域（`SyncableConfig`, `settings.toml`）**：通用偏好、外观与语言、部署策略、方案集定义与文本覆写排序。
- **本机环境域（`LocalMachineConfig`, `local.toml`）**：本机《战争雷霆》安装路径列表、受管资源库路径、窗口几何尺寸、界面密度（`compact` / `standard` / `comfortable`）与更新检查状态。
- **元数据库（`library.db`, SQLite WAL）**：Mod 索引、载具标签、`.bank` 清单、部署账本与游戏版本兼容性记录。
- **Debug / 便携 / 自定义目录隔离**：支持 `--data-dir` / `WT_WINGMAN_DATA_DIR`、程序同级 `.portable` 标记（`<程序目录>/data`），以及 Debug 构建专用 `WT-Wingman-dev` 隔离目录，避免开发构建污染正式版数据。配置或数据库损坏时自动隔离为 `.broken-<unix>` 并从 `.bak` 恢复，通过 `StoreNotice` 横幅清晰提示。
