# 文档索引

[English](index.md) | 中文

<a id="user-documentation"></a>

## 用户文档

- [安装指南](user/install.zh.md)对比安装程序与便携版 zip，并说明哈希校验、SmartScreen 提示、静默安装参数与卸载。
- [使用指南](user/guide.zh.md)介绍游戏目录配置、涂装、语音包、炮镜、自定义文本覆写、方案集切换，以及 WT-Wingman 的文件与日志位置。
- [常见问题与排障](user/faq.zh.md)解答反作弊安全性、`config.blk` 只读保护、语音包 `.bank` 冲突、游戏大更新后文本显示原始键名及一键纯净模式恢复等问题。

<a id="product-and-architecture"></a>

## 产品与架构

- [产品设计与功能规划](design.zh.md)记录全量功能去留分级（`P0` / `P1` / `P2` / `Drop`）、精简 6 页信息架构与基于 `gpui-material` 的原生 Material 3 桌面交互规范。
- [系统架构](architecture.zh.md)说明执行域与安全边界、Cargo Workspace 单向依赖拓扑、UI 垂直功能切片、核心后端子系统（`wingman-blk`、`wingman-mods`、`wingman-loc`）、扩展契约及文件安全不变量。

<a id="development-and-releases"></a>

## 开发与发布

- [贡献指南](../CONTRIBUTING.zh.md)说明 Issue 提交、反作弊与架构合规、PR 评审与上游协作规范。
- [开发指南](development.zh.md)说明分支约定、模块编码规范、测试层级、构建环境、真实游戏目录隔离测试与本地检查项。
- [版本与发布](release.zh.md)定义版本号规则、变更日志规则、Windows 安装包方案与发布流程。
- [安全策略](../SECURITY.md)说明如何私下报告安全漏洞。
