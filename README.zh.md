<p align="center">
  <img src="assets/logo.png" width="128" height="128" alt="WT-Wingman 图标" />
</p>

<h1 align="center">战雷小帮手 (WT-Wingman)</h1>

<p align="center">
  轻快、安全、原生的<strong>《战争雷霆》</strong>桌面辅助工具——一站式管理涂装、语音包、炮镜与自定义文本。
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-0078D4?style=flat-square" alt="Windows 10/11 x64" />
  <img src="https://img.shields.io/badge/Stack-Rust%20%2B%20GPUI%20%2B%20Material%203-E06C2F?style=flat-square" alt="Rust + GPUI + Material 3" />
  <a href="LICENSE"><img src="https://img.shields.io/github/license/wangdiandao/WT-Wingman?style=flat-square&label=License" alt="GPL-3.0-or-later" /></a>
</p>

<p align="center">
  <a href="README.md">English</a> | 中文
</p>

战雷小帮手（WT-Wingman）基于 **Rust**、**GPUI** 与 [`gpui-material`](https://github.com/wangdiandao/gpui-material)（Material 3 Expressive）原生构建，不依赖 Electron 或内嵌浏览器。项目严格限定在《战争雷霆》官方公开支持的文件级自定义机制内（`UserSkins`、`sound/mod`、`UserSights`、`lang` 与 `config.blk` 公开开关），**不读取游戏内存、不注入进程、不触碰反作弊机制**。

> **项目状态**：当前处于仓库与文档规格初始化阶段，尚未进入代码实现；首个公开版本将在 `0.1.0` 发布。

---

## 规划特性

- **概览与一键纯净模式**：自动探测 Steam 与 Gaijin 启动器游戏目录、识别游戏版本与运行状态（`aces.exe`）、安全托管 `config.blk` 开关（改前自动备份），支持按方案集（Loadout）切换整套 Mod 组合或一键切换为**纯净模式**排查游戏问题。
- **涂装管理（`UserSkins`）**：智能识别并导入 `.zip` / `.7z` / `.rar` 压缩包或本地目录，自动展平多余嵌套层级，支持按国家/载具/标签检索、原生 2D 纹理与缩略图预览，并通过硬链接/目录联接实现零空间冗余的启用与停用。
- **语音包与音效管理（`sound/mod`）**：集中管理车组语音包与武器/引擎音效包，提供 `.bank` 文件级**冲突检测**与优先级分层组合（让语音包与音效包安全混搭），并自动联动维护 `sound { enable_mod:b=yes }`。
- **自定义炮镜管理（`UserSights`）**：按具体载具、载具类别或通用 `all_tanks` 分类管理 `.blk` 炮镜文件，内置轻量原生 GPUI Canvas 准星预览与常用参数查看/编辑。
- **自定义文本管理（`lang`）**：采用**声明式覆写编译管线**管理 `lang/*.csv`——安全定制击杀提示、命中反馈、载具与武器名称，避免 Excel 破坏分号转义与 UTF-8 编码，并在游戏大版本更新后一键重编译，彻底告别新载具显示原始键名的问题。
- **安全与日常体验**：受管资源库独立存放于游戏目录之外，支持事务化部署与回滚、游戏运行时写入保护、浅色/深色与 Material 3 动态取色主题，以及简体中文 / English 双语界面。

---

## 文档导航

- **面向用户**：[安装指南](docs/user/install.zh.md) · [使用指南](docs/user/guide.zh.md) · [常见问题与排障](docs/user/faq.zh.md)
- **面向开发者**：[文档索引](docs/index.zh.md) · [产品设计](docs/design.zh.md) · [系统架构](docs/architecture.zh.md) · [开发指南](docs/development.zh.md) · [贡献指南](CONTRIBUTING.zh.md)
- **项目信息**：[版本与发布](docs/release.zh.md) · [变更日志](CHANGELOG.md) · [安全策略](SECURITY.md)

## 免责声明

战雷小帮手（WT-Wingman）为独立开源社区项目，与 Gaijin Network Ltd. 及《战争雷霆》（War Thunder）无任何官方隶属、赞助或合作关系。相关商标与游戏素材版权归各自所有者所有。

## 许可协议

战雷小帮手采用 [GPL-3.0-or-later](LICENSE) 许可协议。
