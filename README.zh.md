<p align="center">
  <img src="assets/logo.png" width="96" height="96" alt="WT-Wingman 图标" />
</p>

<h1 align="center">战雷小帮手 (WT-Wingman)</h1>

<p align="center">
  轻快、安全、原生的<strong>《战争雷霆》</strong>桌面 Mod 管理器——一站式管理涂装、语音包、炮镜、自定义文本、机库与用户任务。
</p>

<p align="center">
  <a href="https://github.com/wangdiandao/WT-Wingman/releases/latest"><img src="https://img.shields.io/github/v/release/wangdiandao/WT-Wingman?style=flat-square&label=Release" alt="最新版本" /></a>
  <img src="https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-0078D4?style=flat-square" alt="Windows 10/11 x64" />
  <a href="LICENSE"><img src="https://img.shields.io/github/license/wangdiandao/WT-Wingman?style=flat-square&label=License" alt="GPL-3.0-or-later" /></a>
</p>

<p align="center">
  <a href="README.md">English</a> | 中文
</p>

战雷小帮手（WT-Wingman）基于 **Rust** 与 **GPUI** 原生构建，不依赖 Electron 或内嵌浏览器。它以支持动态主题色的 Material 3 Expressive 界面集中管理你的各类自定义资源，严格限定在《战争雷霆》官方公开支持的文件级目录与 `config.blk` 开关内，**不读取游戏内存、不注入进程、不触碰反作弊机制**。

---

## 核心特性

- **一目了然的首页与播放集**：自动识别 Steam 与 Gaijin 启动器游戏目录、实时监测游戏版本与 `aces.exe` 运行状态；支持按 **播放集（Playset）** 保存多套 Mod 组合，随时一键切换为 **纯净模式** 排查游戏问题，并自动备份 `config.blk` 支持一键恢复。
- **涂装管理（`UserSkins`）**：拖拽或选择 `.zip` / `.7z` / `.rar` 压缩包与本地文件夹即可导入，支持两阶段扫描纳管现有 Mod、自定义封面预览、DDS 贴图检测与 `.tga`↔`.dds` 无损修复，同盘部署采用 NTFS 硬链接 / 目录联接，零额外磁盘占用。
- **语音包与音效混搭（`sound/mod`）**：集中管理车组语音与武器/引擎音效，内置 `.bank` 文件级 **冲突检测**、拖拽调整优先级、单 `.bank` 独立开关与 FMOD 版本兼容性检查，并自动联动维护 `config.blk` 中的 `enable_mod` 开关。
- **自定义炮镜与原生预览（`UserSights`）**：按具体载具、载具类别或通用 `all_tanks` 分类管理 `.blk` 炮镜，内置原生 GPU Canvas 准星预览（支持日夜背景、照明与归零模拟）、常用参数无损编辑与多账号 UID 同步。
- **自定义文本工作台（`lang`）**：直接读取官方 `lang/*.csv` 在应用内检索、收藏与编辑击杀提示、界面文本与载具名称，通过 `localization.blk` 独立挂载输出；支持导入第三方汉化包前进行三方差异对比，游戏大版本更新后一键重编译，告别新载具显示原始键名。
- **自定义机库与用户任务**：完整管理自定义机库（`hangarBlk` + `content/pkg_local/`）与 `UserMissions/`，支持机库景深/天气微调与任务玩家载具一键替换。
- **省心的日常体验**：游戏运行时自动开启写入保护，支持配置备份导入/导出、脱敏诊断包导出、浅色/深色与 6 套动态主题色、简体中文 / English 双语界面，以及经 SHA-256 校验的应用内更新。

---

## 下载与安装

> **系统要求**：Windows 10 / 11（x64）。

前往 [**最新版本（Releases）**](https://github.com/wangdiandao/WT-Wingman/releases/latest) 选择适合你的版本：

| 安装方式 | 适用场景 | 说明 |
| --- | --- | --- |
| **`WT-Wingman-<版本>-windows-x64-setup.exe`** *（推荐）* | 日常使用与自动更新 | 简体中文 / English 双语安装向导，安装至 `Program Files` 并创建开始菜单快捷方式；后续新版本会在应用内自动提示并校验安装。 |
| **`WT-Wingman-<版本>-windows-x64-portable.zip`** | 免安装 / 移动硬盘便携使用 | 解压后直接运行 `wt-wingman.exe`，内置 `.portable` 标记，全部配置与受管资源库均保存在 `WT-Wingman\data` 目录中。 |

可选：使用同版本附带的 `SHA256SUMS.txt` 核对文件校验值。关于校验方法、SmartScreen 提示、静默安装参数与卸载步骤，见[安装指南](docs/user/install.zh.md)。

---

## 快速开始

1. **连接游戏目录**：首次启动后在 **首页** 或 **设置 → 目录** 点击 **自动检测**（或手动浏览选择包含 `config.blk` 的《战争雷霆》根目录）。
2. **导入或纳管现有 Mod**：将下载好的压缩包直接拖入窗口，或在 **管理** 页点击 **导入**；如果游戏目录里已有涂装、语音包或炮镜，可点击 **扫描全部本地目录** 一键纳管。
3. **编排播放集**：创建一个播放集（例如「陆战常用」「空战语音」），在各分类中勾选需要启用的资源；需要排查问题时，在首页一键切回 **纯净模式** 即可安全卸下全部由 WT-Wingman 管理的链接。
4. **启动游戏**：确认状态就绪后，直接点击首页的 **启动游戏**，或像平常一样通过 Steam / Gaijin 启动器启动《战争雷霆》。

---

## 常见问题

<details>
<summary><strong>使用 WT-Wingman 会触发反作弊（EAC / BattlEye）吗？</strong></summary>

不会。WT-Wingman 仅操作《战争雷霆》官方公开支持的文件级自定义目录（`UserSkins`、`sound/mod`、`UserSights`、`lang`、`UserMissions` 与自定义机库）及 `config.blk` 公开开关，**绝不读取游戏内存、不注入进程、不修改游戏受保护资源**；且在检测到 `aces.exe` 运行时自动锁定写入操作。

</details>

<details>
<summary><strong>为什么建议将资源库目录放在与《战争雷霆》相同的磁盘分区？</strong></summary>

当受管资源库与《战争雷霆》位于同一 NTFS 分区时，WT-Wingman 会优先使用零拷贝的 **硬链接 / 目录联接** 部署涂装与大型语音包，切换播放集几乎瞬间完成且不占双倍空间。可在 **设置 → 目录** 中随时迁移资源库目录。

</details>

<details>
<summary><strong>游戏大版本更新后，自定义文本导致新载具显示原始键名怎么办？</strong></summary>

在 **管理 → 文本** 中，WT-Wingman 会自动检测官方 `lang/*.csv` 基底变化并提示重新编译；只需将修改重新编译挂载到新版官方基底上，即可同时保留你的自定义文案与新版本的全部官方词条。

</details>

<details>
<summary><strong>Windows Defender SmartScreen 弹出「Windows 已保护你的电脑」？</strong></summary>

开源社区版本未购买商业代码签名证书，新版本初次下载可能触发 SmartScreen 提示。请在核对 `SHA256SUMS.txt` 一致后，点击 **更多信息 → 仍要运行**。

</details>

<details>
<summary><strong>如何备份配置或提交问题反馈？</strong></summary>

可在 **设置 → 通用 → 备份与诊断** 中一键导出配置与自定义文本备份（`.zip`），或在遇到问题时导出已自动脱敏的诊断包附在 GitHub Issue 中。

</details>

更多使用技巧与排障方案，请参阅[使用指南](docs/user/guide.zh.md)与[常见问题](docs/user/faq.zh.md)。

---

## 文档导航

- **面向用户**：[安装指南](docs/user/install.zh.md) · [使用指南](docs/user/guide.zh.md) · [常见问题与排障](docs/user/faq.zh.md)
- **面向开发者**：[文档索引](docs/index.zh.md) · [产品设计](docs/design.zh.md) · [系统架构](docs/architecture.zh.md) · [开发指南](docs/development.zh.md) · [贡献指南](CONTRIBUTING.zh.md)
- **项目信息**：[版本与发布](docs/release.zh.md) · [变更日志](CHANGELOG.md) · [安全策略](SECURITY.md)

## 从源码构建

安装 [`rust-toolchain.toml`](rust-toolchain.toml) 指定的 Rust 工具链与 Visual Studio Build Tools（「使用 C++ 的桌面开发」），然后运行：

```powershell
cargo run -p wingman-app --bin wt-wingman
```

代码检查、测试与 NSIS 打包说明见[开发指南](docs/development.zh.md)。

## 免责声明

战雷小帮手（WT-Wingman）为独立开源社区项目，与 Gaijin Network Ltd. 及《战争雷霆》（War Thunder）无任何官方隶属、赞助或合作关系。相关商标与游戏素材版权归各自所有者所有。

## 许可协议

战雷小帮手采用 [GPL-3.0-or-later](LICENSE) 许可协议。
