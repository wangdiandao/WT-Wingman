# Documentation index

English | [中文](index.zh.md)

<a id="user-documentation"></a>

## User documentation

- [Installing WT-Wingman](user/install.md) compares the installer and the portable zip, and covers checksum verification, SmartScreen, silent install flags, and uninstalling.
- [User guide](user/guide.md) walks through game directory setup, user skins, sound mods, custom gun sights, custom localization overlays, loadouts, and where WT-Wingman keeps its files and logs.
- [FAQ and troubleshooting](user/faq.md) answers anti-cheat safety, `config.blk` read-only issues, sound mod conflicts, raw localization keys after game updates, and safe Vanilla recovery.

<a id="product-and-architecture"></a>

## Product and architecture

- [Product design and scope](design.md) records feature scope triage (`P0` / `P1` / `P2` / `Drop`), the 6-page information architecture, and Material 3 Expressive desktop interaction guidelines.
- [System architecture](architecture.md) describes execution domains, Cargo Workspace DAG boundaries, feature-sliced UI modularization, backend subsystems (`wingman-blk`, `wingman-mods`, `wingman-loc`), core extension traits, and safety invariants.

<a id="development-and-releases"></a>

## Development and releases

- [Contributing](../CONTRIBUTING.md) describes issues, anti-cheat and architecture compliance, PR review, and upstream collaboration.
- [Development](development.md) describes branch conventions, module coding rules, testing tiers, build environments, safe isolated testing without touching a real game install, and local verification checks.
- [Versioning and releases](release.md) defines the version policy, changelog rules, Windows NSIS packaging plan, and the release workflow.
- [Security policy](../SECURITY.md) explains how to report vulnerabilities privately.
