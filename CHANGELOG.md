# Changelog

See [versioning and releases](docs/release.md) for the version policy and release process.

## Unreleased

### UI & UX

- Initialized the Rust / GPUI / `gpui-material` desktop UI prototype (`wingman-app`) with a collapsible 3-item sidebar (`Home`, `Manage`, `Settings`), a connected Material 3 pill `ButtonGroup` category switcher on `Manage` (`Skins`, `Sounds`, `Sights`, `Localization`), minimalist file-metadata Cards, dynamic sound `.bank` conflict detection & priority reordering, Vanilla Mode / loadout toggles, and live `zh-CN` / `en-US` language switching backed by mock data.
- Fixed collapsible sidebar icon alignment with the title bar toggle button across expanded and collapsed states, restored Material 3 Expressive button ripple/press morph animations on sidebar navigation items, and removed the hover tooltip overlay on the title bar sidebar toggle button.
- Fixed sound `.bank` conflict badges alternating order and flickering on re-render by computing pack conflicts in deterministic sorted order (`BTreeMap`).

<!--
Group user-visible entries under:
### Core & Game Integration
### Skins, Sounds & Sights
### Localization & Overlays
### UI & UX
### System & Packaging
### Breaking & Migration
-->
