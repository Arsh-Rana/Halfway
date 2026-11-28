## Summary
<!-- Briefly describe what this PR changes and why. -->

## Checklist
- [ ] `cargo fmt --all -- --check` passes
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes
- [ ] `cargo test --workspace` passes (including `FakeWorld` crash-injection tests if applicable)
- [ ] No direct filesystem I/O added inside `crates/engine`
- [ ] Dependency licenses remain compatible with `MIT OR Apache-2.0` (`deny.toml`)
- [ ] Documentation updated (`README.md` / `docs/`)
