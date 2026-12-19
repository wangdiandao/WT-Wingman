# 常见问题与排障

[English](faq.md) | 中文

<a id="anti-cheat"></a>

## 使用 WT-Wingman 会触发 Easy Anti-Cheat / BattlEye 反作弊吗？

不会。WT-Wingman 严格限定在《战争雷霆》官方公开支持的文件级自定义机制内（`UserSkins/`、`sound/mod/`、`UserSights/`、`lang/` 以及 `config.blk` 的 `sound.enable_mod` 与 `debug.testLocalization` 公开开关）。程序仅以普通用户权限运行，绝不读取游戏内存、绝不注入 DLL 或画面 Hook，也绝不修改游戏可执行文件或反作弊组件。

<a id="game-running"></a>

## 为什么游戏运行时会阻止部署或修改 `config.blk`？

《战争雷霆》（`aces.exe`）运行期间会占用已加载的 `.bank` 音频文件，并在退出时重新写回 `config.blk`。在游戏运行时拦截写入，既能避免文件占用报错，也能防止修改的开关在游戏退出瞬间被覆盖失效。请先关闭游戏再应用更改。

<a id="config-blk-readonly"></a>

## 提示 `config.blk` 为只读文件怎么办？

部分玩家会手动把 `config.blk` 设为只读以防止启动器重置画质参数。WT-Wingman 不会静默强行解除只读属性，而是弹出明确提示，由你确认是否临时解锁、备份（`config.blk.wt-wingman.bak`）并无损写入后再按需恢复只读。

<a id="sound-conflicts"></a>

## 两个语音包/音效包冲突或部分声音消失？

《战争雷霆》只从平铺的 `sound/mod/` 目录加载 `.bank` 文件，两个包含同名 `.bank`（例如 `crew_dialogs_ground_zh.bank`）的包无法同时生效。请在 **语音包** 页查看顶部冲突提示，调整上下优先级（高优先级胜出），或在单包详情中关闭不需要的冲突 `.bank` 文件。

<a id="sound-crash-after-patch"></a>

## 游戏大版本更新后出现闪退或静音？

部分大版本会升级游戏的 FMOD 音频引擎版本，旧版 `.bank` 语音包在作者适配前可能引发静音或崩溃。请在 **概览** 页一键开启 **纯净模式（Vanilla Mode）**（或在 **语音包** 页停用旧包），即可立即恢复原版音频，待作者更新后再重新启用。

<a id="raw-localization-keys"></a>

## 游戏更新后新载具或菜单显示原始英文键名（如 `us_m1a2_...`）？

这是因为旧版本的整份 `lang/*.csv` 覆盖了新版本新增的词条。请在 **自定义文本** 页刷新官方最新生成的 `lang/` 基底文件，并点击 **刷新基底并重编译**。WT-Wingman 会将声明式覆写重新叠加到最新基底上，新版本词条不会丢失。

<a id="logs"></a>

## 日志与诊断信息在哪里？

- 安装版：`%LOCALAPPDATA%\WT-Wingman\WT-Wingman\data\logs`
- 便携版：`<程序目录>\WT-Wingman\data\logs`

提交问题反馈时，可在 **设置 → 数据与维护** 中一键导出脱敏诊断包。
