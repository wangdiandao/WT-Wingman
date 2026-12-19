Closes #

## Summary

-

## Verification

- [ ] `git diff --check origin/main`
- [ ] `cargo fmt --all --check` (when Rust code changes)
- [ ] `cargo clippy --locked --workspace --all-targets --all-features -- -D warnings` (when Rust code changes)
- [ ] `cargo test --locked --workspace --all-features` (or the targeted crates)
- [ ] UI changes verified in the running app (`agent-desktop`)
- [ ] Bilingual docs and `CHANGELOG.md` (`Unreleased`) updated where needed
