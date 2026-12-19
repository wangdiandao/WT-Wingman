# 安装 WT-Wingman（战雷小帮手）

[English](install.md) | 中文

> **说明**：项目当前处于初始化与规格设计阶段，预编译安装包将从 `0.1.0` 起在 [GitHub Releases](https://github.com/wangdiandao/WT-Wingman/releases) 发布。

WT-Wingman 支持 Windows 10 与 11（x64）。每个正式版本均提供两种分发包，内置完全相同的原生程序文件：

| 安装方式 | 文件 | 适用场景 |
| --- | --- | --- |
| 安装程序 | `WT-Wingman-<version>-windows-x64-setup.exe` | 日常使用：开始菜单快捷方式、覆盖升级与应用内 SHA-256 校验更新。 |
| 便携版 zip | `WT-Wingman-<version>-windows-x64-portable.zip` | 从任意文件夹或移动硬盘直接运行，无需安装。 |

<a id="verify"></a>

## 校验下载文件

每个 Release 都为每个产物提供 `.sha256` 文件及汇总的 `SHA256SUMS.txt`。在 PowerShell 中运行：

```powershell
Get-FileHash .\WT-Wingman-0.1.0-windows-x64-setup.exe -Algorithm SHA256
```

将输出的哈希值与 `SHA256SUMS.txt` 中对应行比对（不区分大小写）。校验不一致时请勿运行，重新从发布页下载。

<a id="smartscreen"></a>

## Windows SmartScreen 提示

社区开源版本初期未购买商业代码签名证书，新发布版本可能触发 Microsoft Defender SmartScreen 的“Windows 已保护你的电脑”提示。核对 SHA-256 无误后，选择 **更多信息 → 仍要运行**。

<a id="installer"></a>

## 安装版与便携版目录说明

- **安装程序**：无需安装任何特权后台服务；应用配置、资源库元数据与日志默认保存在 `%LOCALAPPDATA%\WT-Wingman\WT-Wingman\data`。
- **静默安装参数（NSIS）**：

```powershell
.\WT-Wingman-0.1.0-windows-x64-setup.exe /S
.\WT-Wingman-0.1.0-windows-x64-setup.exe /S /D=D:\Apps\WT-Wingman
```

- **便携版 zip**：解压后直接运行 `wingman-app.exe`。程序同级附带空 `.portable` 标记文件，全部配置与数据保存在 `WT-Wingman\data` 内。

> **提示**：若涂装与语音包体积较大，建议将 **受管资源库目录** 设置在与《战争雷霆》相同的磁盘分区，以启用零空间冗余的 NTFS 硬链接部署。

<a id="uninstall"></a>

## 卸载

卸载前如希望同步清空游戏目录中由 WT-Wingman 部署的链接，可在应用内先切换至 **纯净模式（Vanilla Mode）**。卸载 WT-Wingman 绝不会删除你的《战争雷霆》游戏本体或 `config.blk.wt-wingman.bak` 备份文件。
