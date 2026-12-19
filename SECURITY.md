# Security policy / 安全策略

## Supported versions / 受支持版本

Once public releases begin (`0.1.0`+), only the latest release receives security fixes.
自 `0.1.0` 公开发布起，仅最新发布版本会获得安全修复。

## Reporting a vulnerability / 报告漏洞

Please **do not** open a public issue for security problems. Report them privately through [GitHub Security Advisories](https://github.com/wangdiandao/WT-Wingman/security/advisories/new) and include:

- affected version and Windows version;
- the component involved (archive importer, `config.blk` patcher, mod deployer, localization compiler, installer or updater);
- steps to reproduce and the impact you observed.

You will receive an acknowledgement within a few days. Fixes are released as soon as practical and credited in the changelog unless you prefer otherwise.

请**不要**通过公开 Issue 报告安全问题，而是通过 [GitHub Security Advisories](https://github.com/wangdiandao/WT-Wingman/security/advisories/new) 私下提交，并附上受影响的版本与 Windows 版本、涉及组件（压缩包导入器、`config.blk` 修改器、Mod 部署引擎、文本编译器、安装包或更新器）、复现步骤与实际影响。我们会在数日内回复，修复发布后会在变更日志中致谢（除非你希望匿名）。

## Scope / 范围

Particularly relevant: path traversal (Zip-Slip) or symlink/junction escapes during archive extraction or mod deployment, unintended modification or deletion of files outside War Thunder customization directories (`UserSkins/`, `sound/mod/`, `UserSights/`, `lang/`, `config.blk`), decompression bombs, and installer/updater integrity.

重点关注：压缩包解压或 Mod 部署过程中的路径穿越（Zip-Slip）与符号链接/联接逃逸、越界修改或删除《战争雷霆》自定义目录（`UserSkins/`、`sound/mod/`、`UserSights/`、`lang/`、`config.blk`）之外的文件、解压炸弹，以及安装包与更新器的完整性校验问题。
