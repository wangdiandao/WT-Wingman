# Installing WT-Wingman

English | [中文](install.zh.md)

> **Note**: WT-Wingman is currently in its initial specification stage. Prebuilt packages will be published on [GitHub Releases](https://github.com/wangdiandao/WT-Wingman/releases) starting with `0.1.0`.

WT-Wingman targets Windows 10 and 11 (x64). Each release will provide two packages containing the same native binary:

| Package | File | Best for |
| --- | --- | --- |
| Installer | `WT-Wingman-<version>-windows-x64-setup.exe` | Daily use: Start Menu shortcut, clean upgrades, and SHA-256 verified in-app updates. |
| Portable zip | `WT-Wingman-<version>-windows-x64-portable.zip` | Running from any folder or external drive with no installation. |

<a id="verify"></a>

## Verify downloads

Every release publishes a `.sha256` file per artifact plus a combined `SHA256SUMS.txt`. In PowerShell:

```powershell
Get-FileHash .\WT-Wingman-0.1.0-windows-x64-setup.exe -Algorithm SHA256
```

Compare the output (case-insensitive) against the matching line in `SHA256SUMS.txt`. Do not run the file if the hash does not match.

<a id="smartscreen"></a>

## Windows SmartScreen notice

Because community releases are not code-signed initially, Windows Defender SmartScreen may display *"Windows protected your PC"*. After verifying the SHA-256 hash, choose **More info → Run anyway**.

<a id="installer"></a>

## Installer & portable layout

- **Installer**: Installs WT-Wingman without requiring any background system service. User settings, managed library metadata, and logs live under `%LOCALAPPDATA%\WT-Wingman\WT-Wingman\data`.
- **Silent install flags** (NSIS):

```powershell
.\WT-Wingman-0.1.0-windows-x64-setup.exe /S
.\WT-Wingman-0.1.0-windows-x64-setup.exe /S /D=D:\Apps\WT-Wingman
```

- **Portable zip**: Extract anywhere and run `wingman-app.exe`. Because an empty `.portable` marker file sits alongside the executable, all app data stays inside `WT-Wingman\data`.

> **Tip**: For zero-duplication NTFS hardlink deployment of large skin and sound libraries, place your **Managed Library** on the same drive volume as your War Thunder installation.

<a id="uninstall"></a>

## Uninstalling

Before uninstalling, you can optionally switch to **Vanilla Mode** inside WT-Wingman if you want deployed links removed from your War Thunder folders cleanly. Uninstalling WT-Wingman never deletes your War Thunder installation or your `config.blk.wt-wingman.bak` backup.
