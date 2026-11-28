# Third-Party Licenses

Fold's core crates (`storage`, `engine`, `worker`, `fold-cli`) are dual-licensed under **MIT OR Apache-2.0**.

## Core Rust Dependencies

All direct and transitive dependencies in `Cargo.lock` use permissive open-source licenses compatible with `MIT OR Apache-2.0`:

- `crc32fast`, `sha2`, `flate2`, `tar`, `serde`, `serde_json`, `thiserror`, `aes-gcm`, `pbkdf2`, `getrandom`: `MIT OR Apache-2.0`
- `zstd` / `zstd-sys`: `MIT` / `BSD-3-Clause` (permissive)
- `zlib-rs` / `miniz_oxide`: `Zlib` / `MIT OR Zlib OR Apache-2.0`
- `proptest` (dev-dependency), `tempfile` (dev-dependency): `MIT OR Apache-2.0`
- `unicode-ident`: `(MIT OR Apache-2.0) AND Unicode-3.0`
- `memchr`: `Unlicense OR MIT`

## Inspiration & Licensing Separation

- **[HatchZip](https://github.com/xevrion/hatchzip)**: Inspiring Rust in-place ZIP extractor, dual-licensed under `MIT OR Apache-2.0` (with a separate `LICENSE-UNRAR` for its unrar integration). No HatchZip source code was copied into Fold.
- **Optional External Worker Plugins (not linked in core)**:
  - `unrar`: Proprietary/freeware UnRAR license (prohibits reconstructing RAR compression; keeps core clean by living in an optional, separately-built `fold-worker` binary).
  - `libdar` (GPL) & `wimlib` (GPL/LGPL): Copyleft licenses; kept strictly out of the core workspace and built/distributed only as optional separate worker binaries if enabled.
