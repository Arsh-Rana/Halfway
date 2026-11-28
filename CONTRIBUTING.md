# Contributing to Fold

Thank you for contributing to Fold! Because Fold performs destructive in-place operations in Space-saver mode, **correctness and crash safety come first**.

## Building & Testing

```bash
# Format check
cargo fmt --all -- --check

# Lint check
cargo clippy --workspace --all-targets -- -D warnings

# Run all core workspace tests (including crash-injection & proptest)
cargo test --workspace

# Build React + TypeScript UI
cd ui && npm install && npm run build
```

## Commit Style

Use concise Conventional Commits (`feat:`, `fix:`, `docs:`, `test:`, `chore:`, `ci:`).

## Pull Request Checklist

- [ ] No direct filesystem I/O added inside `crates/engine` (must go through `storage` traits).
- [ ] Any new destructive path step has a `FakeWorld` crash-injection test.
- [ ] New dependencies checked against `deny.toml` (no GPL/proprietary crates linked into core).
- [ ] `cargo fmt`, `cargo clippy -D warnings`, and `cargo test --workspace` pass.
- [ ] Updated `README.md` / `docs/` if user-facing behavior or format support changed.
