# Contributing to WT-Wingman

English | [中文](CONTRIBUTING.zh.md)

## Issues and pull requests

- Report security vulnerabilities privately as described in the [security policy](SECURITY.md), not in a public issue.
- Search existing issues and PRs before opening a new one. Bug reports should include a minimal reproduction, operating system and version, War Thunder client type (Steam / Gaijin Launcher) and version, and expected vs. observed behavior. Feature proposals should describe the concrete daily use case and explain how it fits within WT-Wingman's scope in the [product design](docs/design.md).
- Branch from the latest `main` using `<type>/<short-topic>` (for example `feat/blk-parser`, `fix/loc-csv-bom`, `docs/architecture-update`). Keep each PR focused on a single problem and link the corresponding issue. See [branch naming conventions](docs/development.md#contribution-workflow-and-branch-naming).

## Scope, anti-cheat, and architecture compliance

- **Strict file-level customization boundary**: WT-Wingman only interacts with official, file-level War Thunder customization mechanisms (`UserSkins/`, `sound/mod/`, `UserSights/`, `lang/`, and documented `config.blk` switches). Pull requests introducing memory reading, process injection, hooks, macros, or anything that risks violating Gaijin Terms of Service or Easy Anti-Cheat / BattlEye rules will be rejected.
- Feature additions and UI changes must respect the [product design and anti-bloat principles](docs/design.md) and the [system architecture boundaries](docs/architecture.md):
  - Never add GPUI or UI dependencies to `wingman-core` or lower crates (`wingman-{blk,config,game,mods,loc,sys}`).
  - Keep `wingman-app` organized as independent feature slices (`shell` + `features/*`); do not introduce global god-structs or global modal enums.
  - Follow Material 3 Expressive patterns via `gpui-material`: inline controls for simple toggles, slide-over `SideSheet` for details/forms/previews/editors, and modal dialogs only for destructive confirmations.
- Proposals to introduce features marked as `Drop` in [the feature scope triage](docs/design.md#part-1-feature-scope-and-triage) require an issue explaining why they belong in the core companion rather than an external tool.

## PR review and merge

- Follow the [coding conventions](docs/development.md#coding-conventions) and [testing conventions](docs/development.md#testing-conventions). Contributors are responsible for reviewing and verifying all submitted code, including AI-assisted work.
- When a change updates public crate traits, localization overlay schemas, or `wingman-config` schemas, document the exact signatures, compatibility impact, and migration path in [the changelog](CHANGELOG.md).
- Record reproducible verification commands, target platform, and results in the PR description. Include screenshots or recordings for visual UI changes.
- Record user-visible changes under `Unreleased` in [CHANGELOG.md](CHANGELOG.md). Pure documentation changes are excluded; see [changelog rules](docs/release.md#changelog).
- PRs merge after maintainer approval, resolution of review comments, and green required CI checks on the latest commit.

## Upstream issues and contributions

Report issues directly to the upstream project when behavior belongs outside WT-Wingman:

- Material 3 theming, components, and desktop window chrome belong in [`gpui-material`](https://github.com/wangdiandao/gpui-material).
- Reusable control behavior, focus, and IME handling belong in GPUI Kit's `gpui-base`.
- Windowing, GPU rendering, and platform events belong in Zed's GPUI.
- Game client bugs, FMOD bank engine updates, or missing official localization keys belong to Gaijin / War Thunder.

When an upstream bug impacts WT-Wingman, link the upstream issue or PR from a local tracking issue and document any temporary workaround along with its removal condition. See [upstream contributions](docs/development.md#upstream-contributions).
