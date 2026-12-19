# 版本与发布

[English](release.md) | 中文

<a id="version-policy"></a>

## 版本号规则

Workspace 内全部 Crate 统一使用根清单 `[workspace.package]` 的语义化版本号，首个公开发布版本为 `0.1.0`。

1. **`0.y.z`（`1.0.0` 之前）**
   - 递增 `minor`（`y`，同时将 `z` 归零）：面向用户的新功能、核心能力扩展，或 `wingman-config` / 自定义文本覆写 Schema 的破坏性变更。
   - 递增 `patch`（`z`）：向后兼容的缺陷修复、游戏格式适配更新、依赖安全补丁与交互微调。
   - 同一版本混合多种变更时采用最高适用级别，并在 [CHANGELOG.md](../CHANGELOG.md) 中写明迁移步骤。
2. **`1.0.0` 及之后**：严格遵循 [SemVer 2.0.0](https://semver.org/lang/zh-CN/)。
   - `major`：配置/数据库 Schema、覆写包格式或公开契约的不兼容变更。
   - `minor`：向后兼容的新功能与公开弃用。
   - `patch`：向后兼容的缺陷修复与安全补丁。

<a id="changelog"></a>

## 变更日志

面向用户的变更在 PR 合并时记入 [CHANGELOG.md](../CHANGELOG.md) 的 `Unreleased`，包括新功能、可感知修复、安全与性能改进、平台要求变化以及配置/覆写迁移说明。纯文档、仅 CI 调整或无外部影响的内部重构不写入变更日志。

条目按以下分组归类：
- `Core & Game Integration`
- `Skins, Sounds & Sights`
- `Localization & Overlays`
- `UI & UX`
- `System & Packaging`
- `Breaking & Migration`

准备发版时：

1. 对照上一个发布 tag 至今的全部提交核对 `Unreleased`。
2. 将本次变更移至 `## X.Y.Z - YYYY-MM-DD` 标题下，并在顶部保留空的 `## Unreleased` 节。
3. 在版本节末尾附贡献者列表与 `Full Changelog` 对比链接，直接作为 GitHub Release 正文。

<a id="windows-nsis-packaging"></a>

## Windows 安装包方案（NSIS 3.x + 便携版 ZIP）

Windows 平台分发统一锁定为 **NSIS 3.x（MUI2）** 与可复现的**便携版 ZIP**（不维护并行的 WiX/MSI 安装包）：

- **安装程序（`WT-Wingman-<version>-windows-x64-setup.exe`）**：支持简体中文 / English 双语向导，无需任何特权后台服务，注册开始菜单/可选桌面快捷方式与添加/删除程序条目，支持 `/S` 静默升级并在覆盖更新前优雅关闭运行中的实例。
- **便携版压缩包（`WT-Wingman-<version>-windows-x64-portable.zip`）**：内含 `WT-Wingman\` 目录，包含可执行文件、`LICENSE`、`THIRD-PARTY-LICENSES.txt` 与空的 `.portable` 标记文件；存在该标记时全部配置、资源库元数据与日志均保存在 `WT-Wingman\data`。
- **校验和**：每个 Release 均附带各产物同名 `.sha256` 文件与汇总 `SHA256SUMS.txt`，应用内更新强制校验 SHA-256 摘要通过后才允许安装。
- **Release 构建配置**：`[profile.release]` 使用 `lto = "thin"`、`codegen-units = 4` 与 `strip = "debuginfo"`，在缩减体积的同时保留崩溃回溯中的可读符号名。

<a id="prepare-and-publish"></a>

## 准备与发布

1. **发布 PR**：更新 `[workspace.package].version`（及内部 crate 依赖版本）、刷新 `Cargo.lock`、整理 `CHANGELOG.md` 并核对双语文档。
2. **CI 与桌面冒烟检查**：确认 `main` 上全部必选 CI 检查通过（格式化、Clippy、Rustdoc、无头测试、`gpui_material::test` 界面测试、`cargo deny`、第三方许可证检查），并在模拟《战争雷霆》目录上完成 Windows 桌面冒烟测试（目录探测、涂装/语音包/炮镜部署、自定义文本编译与重编译、纯净模式还原及 `config.blk` 备份）。
3. **打标与发布**：在 `main` 上推送带附注的 `vX.Y.Z` tag，触发 Windows 发布工作流校验 tag、版本号与 `CHANGELOG.md` 一致性，使用 `SOURCE_DATE_EPOCH` 构建 NSIS 安装包与便携版 zip、生成 SHA-256 校验文件并发布 GitHub Release（含 `-` 后缀如 `0.2.0-rc.1` 的版本号发布为预发布版本）。
