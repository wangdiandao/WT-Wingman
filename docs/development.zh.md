# 开发指南

[English](development.md) | 中文

<a id="contribution-workflow-and-branch-naming"></a>

## 贡献流程、分支命名与 Issue / PR 格式

- 范围合规、反作弊红线与评审要求见[贡献指南](../CONTRIBUTING.zh.md)。
- 从最新 `main` 创建分支，使用小写英文与连字符 `<类型>/<简短主题>`（如 `feat/blk-parser`、`fix/loc-csv-bom`、`docs/architecture-update`），并在 PR 说明中关联对应 Issue。
- 前缀按改动目的选用：`feat/`、`fix/`、`docs/`、`test/`、`refactor/`、`ci/`、`chore/`、`release/`。
- **Issue 格式**：用户缺陷报告与功能建议统一使用 `.github/ISSUE_TEMPLATE/` 下的双语模板；工程/开发跟踪 Issue 标题采用 `<模块/主题>: <简明目标>`，正文按 `## Problem`（或 `## Summary`）、`## Scope`、`## Acceptance` 三段组织。
- **PR 格式**：PR 标题采用 Conventional Commits 格式（`<type>(<scope>): <concise summary>`），正文按 [`.github/pull_request_template.md`](../.github/pull_request_template.md) 填写 `Closes #<Issue编号>`、`## Summary` 与可复现的 `## Verification` 验证命令及结果。

<a id="workspace-and-module-organization"></a>

## Workspace 与模块组织

WT-Wingman 规划通过多 Crate Workspace 在编译期强制单向依赖 DAG，完整拓扑见[系统架构](architecture.zh.md#workspace-module-layout-and-dependency-dag)：

- **无头核心与适配层（`crates/wingman-{blk,config,sys,game,mods,loc,core}`）**：承载全部 `.blk` 解析、双域配置与数据库、OS 抽象、游戏目录探测、Mod 部署、自定义文本编译与单写者编排逻辑，零 GPUI 依赖。
- **UI 底座（`crates/wingman-ui-kit`）**：基于 `gpui-material` 的轻量设计系统薄层（主题 Token、分段复合件、虚拟列表、2D 纹理与 Canvas 炮镜预览器），不持有业务领域状态。
- **桌面主程序（`crates/wingman-app`）**：严格采用 **Shell + 垂直功能切片** 结构（`shell/` + `features/{overview,skins,sounds,sights,localization,settings}/`）。Workspace 初始化后由自动化 DAG 测试持续守护依赖方向与零交叉引用约束，全部 Crate 继承根清单的 `[workspace.lints.rustdoc]`（`broken_intra_doc_links = "deny"`）。

<a id="coding-conventions"></a>

## 编码规范

- **文档先行**：从[文档索引](index.zh.md)定位当前规格。涉及架构、Schema 契约或用户可见行为变更时，在同一个 PR 中同步更新中英双语文档（`*.md` 与 `*.zh.md`）。
- **严守模块与切片边界**：
  - `wingman-core` 及更底层 crate 保持 100% 无头可测。
  - 每个 UI 功能模块独占自身的 GPUI `Entity`、`TextFieldState`、`ScrollHandle` 及局部 `SideSheet` / 确认视图；禁止向根窗口塞入跨页字段或维护全局弹窗大枚举。
- **禁止纯假数据 UI 堆砌**：`wingman-app` 中呈现的每个控件必须对应 `wingman-core` 中真实存在的 `AppCommand` 与 `AppSnapshot` 分域切片。
- **无损与原子文件操作**：
  - 配置文件、`.blk` 修补结果与编译输出的 `lang/*.csv` 统一经过同目录 `tempfile -> sync_all -> atomic rename` 落盘。
  - 压缩包解压与 Mod 部署强制校验路径穿越（Zip-Slip）、符号链接/联接逃逸，以及 `aces.exe` 运行时写入保护。
- **Rust 工程约定**：收窄内部可见性（`pub(super)` / `pub(crate)`），库边界使用 `thiserror` 明确领域错误类型，优先静态分发与封闭枚举，避免无必要的动态虚表。

<a id="testing-conventions"></a>

## 测试规范

按待验证行为选择最低有效测试层级：

| 层级 | 机制与位置 | 覆盖范围 |
| --- | --- | --- |
| 纯逻辑单元测试 | `crates/` 下的普通 `#[test]` | `.blk` 保格式往返解析与局部修补、CSV 分号/BOM 读写与覆写编译、`.bank` 冲突图计算、Zip-Slip 路径防护与配置 Schema 迁移。 |
| 无头核心集成测试 | `crates/wingman-core/tests/` | 在临时模拟游戏目录上端到端验证 `AppCoordinator` 命令串行化、事务化部署与纯净模式回滚、大版本更新后 `lang/` 重编译及 `aces.exe` 写入锁。 |
| 无头 UI 集成测试 | 基于 `gpui_material::test` 的 `#[gpui::test]` | 功能切片渲染、`UiStore` 分域增量刷新、`SideSheet` 开关与焦点恢复、Canvas 炮镜预览与检索筛选闭环。 |
| 桌面冒烟与真机验证 | 手工 / `agent-desktop` | 全局拖放导入、窗口几何持久化、主题与密度切换、资源管理器定位与系统 IME 输入法行为。 |

测试编写约定：

- 不依赖 GPUI `App` / `Window` 时优先使用普通 `#[test]`。
- 一切文件系统测试均在 `tempfile::TempDir` 构造的模拟游戏目录上执行，**严禁**指向开发者本机真实《战争雷霆》安装目录。
- 保持高信噪比，行为演进时及时清理过时测试夹具。

<a id="upstream-contributions"></a>

## 上游贡献

- 确认 `gpui-material`、`gpui-base` 或 GPUI 存在缺陷时，先基于当前锁定版本构造最小复现。
- 遵循对应上游仓库的贡献、测试与许可规则，保持补丁最小化。
- 在本地跟踪 Issue 中关联上游 Issue / PR，并记录临时适配逻辑的移除条件。

<a id="development-environment"></a>

## 开发环境

安装 [Rustup](https://rustup.rs/) 并与 [`rust-toolchain.toml`](../rust-toolchain.toml) 中锁定的工具链版本保持一致。

> 当前以 **Windows** 作为首要受支持的开发与桌面目标；macOS 与 Linux 支持在规划中。Workspace 初始化后，CI 将同时在 Ubuntu 与 macOS 上对无头 crate 运行 Clippy，确保非 Windows 代码路径持续可编译。

| 平台 | 支持状态 | 构建依赖 |
| --- | --- | --- |
| Windows 11 x64 | 受支持 | Visual Studio Build Tools（「使用 C++ 的桌面开发」工作负载，含 MSVC x64 与 Windows SDK）。 |
| macOS（Apple Silicon / x64） | 规划中 | Xcode 命令行工具。 |
| Linux（Ubuntu 24.04 x64） | 规划中 | 标准 Rust/C 编译工具链及 GPUI 所需的 Wayland/X11 开发头文件。 |

在并行 Git worktree 中开发时，将 `CARGO_TARGET_DIR` 指向主检出的 `target` 目录以复用增量构建缓存。多个 worktree 交替构建同一 crate 时，若测试结果与改动不符，先执行 `cargo clean -p <crate>` 再重新验证。

<a id="safe-local-testing"></a>

### 本地测试与真实游戏目录隔离

- **严禁在开发调试中指向真实《战争雷霆》安装目录**：本地联调统一使用包含示例 `config.blk`、`UserSkins/`、`sound/mod/`、`UserSights/` 与 `lang/` 的临时模拟游戏目录。
- 调试客户端时使用 `--data-dir <临时目录>`（或 `WT_WINGMAN_DATA_DIR`），避免改写日常使用的受管资源库。
- Debug 构建（`debug_assertions`）默认与已安装的正式版隔离：默认数据目录为 `%LOCALAPPDATA%\WT-Wingman\WT-Wingman-dev\data`，单实例锁标识为 `io.github.wangdiandao.wt-wingman.dev`。
- 在可执行文件同目录放置空文件 `.portable` 可进入便携模式（数据位于 `<程序目录>\data`）；`--data-dir` 与 `WT_WINGMAN_DATA_DIR` 仍然优先。

<a id="supply-chain-checks"></a>

## 供应链与第三方许可证声明

- Workspace 初始化后，CI 将使用固定版本并经 SHA-256 校验的 `cargo-deny` 运行 `cargo deny --locked check`，执行 [`deny.toml`](../deny.toml) 策略：RustSec 安全公告与已撤回（yanked）的 crate 直接失败；禁止 `openssl-sys` / `native-tls`（TLS 统一使用 `rustls`）；仅允许 crates.io 来源；所有依赖许可证必须在与 `GPL-3.0-or-later` 兼容的白名单内。
- 正式发布包将随 `LICENSE` 一同分发自动生成的 `THIRD-PARTY-LICENSES.txt`，并在 `Cargo.lock` 变化时由 CI 强制校验更新。

<a id="local-checks"></a>

## 本地检查

提交或更新 PR 前，按改动范围运行检查：

```powershell
git diff --check origin/main
```

Workspace 初始化后，同时执行以下 Rust 质量门禁：

```powershell
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
$env:RUSTDOCFLAGS = '-D warnings'; cargo doc --locked --workspace --no-deps --all-features
cargo test --locked --workspace --all-features
# 依赖有变化时
cargo deny --locked check
```
