# Format Support Matrix & Licensing

Format detection uses **magic bytes only** (`detect_format` in `crates/engine/src/formats.rs`), never file extensions. Unknown magic bytes are rejected.

| Format | Extract | Create | Space-Free Strategy | Mode Policy | Library / Engine | License Notes |
|---|---|---|---|---|---|---|
| `.zip` | **Done** | **Done** | Reverse truncate | All modes | Native Rust (`flate2`) | MIT / Apache-2.0 |
| `.tar.gz` | **Done** | **Done** | Hole punching | All modes (Safe fallback) | Native Rust (`tar` + `flate2`) | MIT / Apache-2.0 |
| `.tar.zst` | Planned | Planned | Hole punching | All modes (Safe fallback) | `tar` + `zstd` | MIT / BSD |
| `.zipx` | Planned | No | Reverse truncate | Worker (unsupported methods reported per-entry) | `libarchive` / 7z | BSD |
| `.7z` | Planned | Planned | Hole punch per solid block | Worker | `sevenz-rust` / `libarchive` | Apache-2.0 / BSD |
| `.rar`, `.r00` | Planned | **No** (closed) | Hole punch / delete consumed volumes | Worker | `unrar` | UnRAR freeware (forbids creating RARs) |
| `.rev` | Repair only | No | N/A (RAR volume repair) | Worker | `unrar` / recovery | UnRAR |
| `.cab` | Planned | No | Reverse truncate per folder | Worker | `cab` crate / `libarchive` | MIT / BSD |
| `.lzh`, `.lha` | Planned | No | Reverse truncate after header scan | Worker | `libarchive` / `unar` | BSD / LGPL |
| `.arj`, `.arc`, `.zoo`, `.pak` | Planned | No | **Safe-only** | Sandboxed worker | `unar` (XADMaster) | LGPL |
| `.ace`, `.sit`, `.sitx`, `.pea` | Planned | No | **Safe-only** | Sandboxed worker (security warning) | `unar` / `unace-ee` | LGPL / Spec |
| `.dar` | Planned | No | Delete each slice | Optional separate plugin | `libdar` | **GPL** (not linked in core) |
| `.wim`, `.swm`, `.esd` | Planned | Maybe | Hole punch / delete `.swm` parts | Optional separate plugin | `wimlib` | **GPL / LGPL** (not linked in core) |
| `.uha` | **Unsupported** | No | None | Rejected clearly | None (no maintained open decoder) | N/A |

## License Separation Policy

Core crates (`storage`, `engine`, `worker`, `fold-cli`) are strictly `MIT OR Apache-2.0`. Copyleft (`libdar` GPL, `wimlib` GPL/LGPL) and restricted (`unrar`) decoders are never linked into core crates; they run only as optional, separately built worker plugins over the JSON stdin/stdout IPC boundary.
