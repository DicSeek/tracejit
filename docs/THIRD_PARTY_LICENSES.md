# Third-party license audit

Checked on 2026-12-09. All 6 workspace crates declare `GPL-3.0-only`.
The root `LICENSE` matches the official GPL v3 text after whitespace normalization.
[GNU GPL v3 text](https://www.gnu.org/licenses/gpl-3.0.txt).

All 276 third-party Rust crate versions have an accepted
license path. The inventory includes transitive and target-specific dependencies
from locked Cargo metadata. The benchmark scripts use Python 3.11+ and have
zero third-party imports in the static AST scan.

The check evaluates Cargo license declarations against the workspace allowlist.
Each `AND` clause on a passing path must qualify. `OR` and the legacy `/`
operator allow a choice. A license with a `WITH` exception is evaluated as
a pair. Bundled source requires its own license review, as recorded below for
SQLite. Applicable notices and redistribution terms still apply.

The compatibility reference is the [FSF license list](https://www.gnu.org/licenses/license-list.html).

## Declared license distribution

Counts are grouped by Cargo's declared expressions. The table normalizes whitespace.

| Declared license expression | Crate versions |
| --- | ---: |
| `MIT OR Apache-2.0` | 177 |
| `MIT` | 31 |
| `Apache-2.0 OR MIT` | 15 |
| `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` | 13 |
| `MIT/Apache-2.0` | 9 |
| `Unlicense OR MIT` | 9 |
| `Apache-2.0` | 3 |
| `Zlib` | 3 |
| `(MIT OR Apache-2.0) AND Unicode-3.0` | 2 |
| `BSD-2-Clause OR Apache-2.0 OR MIT` | 2 |
| `MIT OR Apache-2.0 OR LGPL-2.1-or-later` | 2 |
| `Unlicense/MIT` | 2 |
| `(Apache-2.0 OR MIT) AND BSD-3-Clause` | 1 |
| `Apache-2.0 / MIT` | 1 |
| `Apache-2.0 WITH LLVM-exception` | 1 |
| `Apache-2.0/MIT` | 1 |
| `BSD-3-Clause` | 1 |
| `CC0-1.0 OR MIT-0 OR Apache-2.0` | 1 |
| `MIT-0` | 1 |
| `Zlib OR Apache-2.0 OR MIT` | 1 |

## Special license cases

- `ambient-authority 0.0.2`, `cap-primitives 4.0.3`, `cap-std 4.0.3`, `fs-set-times 0.20.4`, `io-extras 0.19.1`, `io-lifetimes 2.0.4`, `io-lifetimes 3.0.2`, `linux-raw-sys 0.12.1`, `rustix 1.1.6`, `rustix-linux-procfs 0.1.1`, `wasi 0.11.1+wasi-snapshot-preview1`, `wasip2 1.0.4+wasi-0.2.12`, `winx 0.36.5`, `wit-bindgen 0.57.1`. The allowlist includes `Apache-2.0 WITH LLVM-exception` as a complete pair. [LLVM licensing policy](https://llvm.org/docs/DeveloperPolicy.html#new-llvm-project-license).
- `unicode-ident 1.0.27`, `unicode-normalization 0.1.26`. The `Unicode-3.0` terms apply alongside the chosen `MIT` or `Apache-2.0` terms.
- `encoding_rs 0.8.44`. The `BSD-3-Clause` terms apply alongside the chosen `Apache-2.0` or `MIT` terms.
- `r-efi 5.3.0`, `r-efi 6.0.0`. `LGPL-2.1-or-later` is one offered option. These crates also offer `MIT` or `Apache-2.0`.
- `dunce 1.0.5`. `CC0-1.0` appears as an alternative in these declarations.
- `borrow-or-share 0.2.4`, `dunce 1.0.5`. `MIT-0` appears both as a standalone declaration and as an alternative.
- `libsqlite3-sys 0.37.0` declares `MIT`. Its active `bundled` feature compiles the SQLite C amalgamation shipped with the crate. SQLite's upstream source is dedicated to the public domain. [SQLite copyright](https://sqlite.org/copyright.html).

## Complete third-party Rust inventory

| Crate | Version | Declared license expression |
| --- | --- | --- |
| `aead` | `0.5.2` | `MIT OR Apache-2.0` |
| `aes` | `0.8.4` | `MIT OR Apache-2.0` |
| `aes-gcm` | `0.10.3` | `Apache-2.0 OR MIT` |
| `ahash` | `0.8.16` | `MIT OR Apache-2.0` |
| `aho-corasick` | `1.1.5` | `Unlicense OR MIT` |
| `allocator-api2` | `0.2.22` | `MIT OR Apache-2.0` |
| `ambient-authority` | `0.0.2` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| `anstream` | `1.0.1` | `MIT OR Apache-2.0` |
| `anstyle` | `1.0.15` | `MIT OR Apache-2.0` |
| `anstyle-parse` | `1.0.1` | `MIT OR Apache-2.0` |
| `anstyle-query` | `1.1.6` | `MIT OR Apache-2.0` |
| `anstyle-wincon` | `3.0.12` | `MIT OR Apache-2.0` |
| `anyhow` | `1.0.105` | `MIT OR Apache-2.0` |
| `arc-swap` | `1.9.5` | `MIT OR Apache-2.0` |
| `arraydeque` | `0.5.1` | `MIT/Apache-2.0` |
| `autocfg` | `1.5.1` | `Apache-2.0 OR MIT` |
| `bit-set` | `0.8.0` | `Apache-2.0 OR MIT` |
| `bit-vec` | `0.8.0` | `Apache-2.0 OR MIT` |
| `bitflags` | `1.3.2` | `MIT/Apache-2.0` |
| `bitflags` | `2.13.2` | `MIT OR Apache-2.0` |
| `block-buffer` | `0.10.4` | `MIT OR Apache-2.0` |
| `borrow-or-share` | `0.2.4` | `MIT-0` |
| `bstr` | `1.14.0` | `MIT OR Apache-2.0` |
| `bumpalo` | `3.20.4` | `MIT OR Apache-2.0` |
| `bytecount` | `0.6.9` | `Apache-2.0/MIT` |
| `bytes` | `1.12.2` | `MIT` |
| `camino` | `1.2.6` | `MIT OR Apache-2.0` |
| `cap-primitives` | `4.0.3` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| `cap-std` | `4.0.3` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| `cc` | `1.13.0` | `MIT OR Apache-2.0` |
| `cfg-if` | `1.0.5` | `MIT OR Apache-2.0` |
| `cipher` | `0.4.4` | `MIT OR Apache-2.0` |
| `clap` | `4.6.10` | `MIT OR Apache-2.0` |
| `clap_builder` | `4.6.10` | `MIT OR Apache-2.0` |
| `clap_derive` | `4.6.9` | `MIT OR Apache-2.0` |
| `clap_lex` | `1.1.2` | `MIT OR Apache-2.0` |
| `clru` | `0.6.3` | `MIT` |
| `colorchoice` | `1.0.6` | `MIT OR Apache-2.0` |
| `core_detect` | `1.0.0` | `MIT/Apache-2.0` |
| `cpufeatures` | `0.2.17` | `MIT OR Apache-2.0` |
| `crc32fast` | `1.5.6` | `MIT OR Apache-2.0` |
| `crossbeam-channel` | `0.5.17` | `MIT OR Apache-2.0` |
| `crossbeam-utils` | `0.8.23` | `MIT OR Apache-2.0` |
| `crypto-common` | `0.1.7` | `MIT OR Apache-2.0` |
| `ctr` | `0.9.2` | `MIT OR Apache-2.0` |
| `dashmap` | `6.2.1` | `MIT` |
| `data-encoding` | `2.11.1` | `MIT` |
| `defmt` | `0.3.101` | `MIT OR Apache-2.0` |
| `defmt` | `1.2.0` | `MIT OR Apache-2.0` |
| `defmt-macros` | `1.2.0` | `MIT OR Apache-2.0` |
| `defmt-parser` | `1.1.0` | `MIT OR Apache-2.0` |
| `deranged` | `0.5.9` | `MIT OR Apache-2.0` |
| `digest` | `0.10.7` | `MIT OR Apache-2.0` |
| `dunce` | `1.0.5` | `CC0-1.0 OR MIT-0 OR Apache-2.0` |
| `email_address` | `0.2.10` | `MIT OR Apache-2.0` |
| `encoding_rs` | `0.8.44` | `(Apache-2.0 OR MIT) AND BSD-3-Clause` |
| `equivalent` | `1.0.3` | `Apache-2.0 OR MIT` |
| `errno` | `0.3.15` | `MIT OR Apache-2.0` |
| `fallible-iterator` | `0.3.0` | `MIT/Apache-2.0` |
| `fallible-streaming-iterator` | `0.1.9` | `MIT/Apache-2.0` |
| `fancy-regex` | `0.20.2` | `MIT` |
| `faster-hex` | `2.1.0` | `MIT` |
| `fastrand` | `2.5.0` | `Apache-2.0 OR MIT` |
| `filetime` | `0.2.30` | `MIT/Apache-2.0` |
| `find-msvc-tools` | `0.1.17` | `MIT OR Apache-2.0` |
| `fluent-uri` | `0.4.1` | `MIT` |
| `fnv` | `1.0.7` | `Apache-2.0 / MIT` |
| `foldhash` | `0.1.5` | `Zlib` |
| `foldhash` | `0.2.0` | `Zlib` |
| `fs-set-times` | `0.20.4` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| `generic-array` | `0.14.7` | `MIT` |
| `getrandom` | `0.2.17` | `MIT OR Apache-2.0` |
| `getrandom` | `0.3.4` | `MIT OR Apache-2.0` |
| `getrandom` | `0.4.3` | `MIT OR Apache-2.0` |
| `ghash` | `0.5.1` | `Apache-2.0 OR MIT` |
| `gix` | `0.91.0` | `MIT OR Apache-2.0` |
| `gix-actor` | `0.45.0` | `MIT OR Apache-2.0` |
| `gix-attributes` | `0.38.0` | `MIT OR Apache-2.0` |
| `gix-bitmap` | `0.6.2` | `MIT OR Apache-2.0` |
| `gix-chunk` | `0.10.2` | `MIT OR Apache-2.0` |
| `gix-command` | `0.12.2` | `MIT OR Apache-2.0` |
| `gix-commitgraph` | `0.43.0` | `MIT OR Apache-2.0` |
| `gix-config` | `0.63.0` | `MIT OR Apache-2.0` |
| `gix-config-value` | `0.21.2` | `MIT OR Apache-2.0` |
| `gix-date` | `0.19.0` | `MIT OR Apache-2.0` |
| `gix-diff` | `0.71.0` | `MIT OR Apache-2.0` |
| `gix-dir` | `0.33.0` | `MIT OR Apache-2.0` |
| `gix-discover` | `0.58.0` | `MIT OR Apache-2.0` |
| `gix-encoding` | `0.1.0` | `MIT OR Apache-2.0` |
| `gix-error` | `0.5.3` | `MIT OR Apache-2.0` |
| `gix-filter` | `0.37.0` | `MIT OR Apache-2.0` |
| `gix-fs` | `1.0.0` | `MIT OR Apache-2.0` |
| `gix-glob` | `0.30.0` | `MIT OR Apache-2.0` |
| `gix-hash` | `0.29.0` | `MIT OR Apache-2.0` |
| `gix-hashtable` | `0.19.0` | `MIT OR Apache-2.0` |
| `gix-ignore` | `0.25.0` | `MIT OR Apache-2.0` |
| `gix-imara-diff` | `0.3.4` | `Apache-2.0` |
| `gix-index` | `0.59.0` | `MIT OR Apache-2.0` |
| `gix-lock` | `27.0.0` | `MIT OR Apache-2.0` |
| `gix-macros` | `0.2.2` | `MIT OR Apache-2.0` |
| `gix-note` | `0.4.0` | `MIT OR Apache-2.0` |
| `gix-object` | `0.67.0` | `MIT OR Apache-2.0` |
| `gix-odb` | `0.88.0` | `MIT OR Apache-2.0` |
| `gix-pack` | `0.78.0` | `MIT OR Apache-2.0` |
| `gix-packetline` | `0.24.2` | `MIT OR Apache-2.0` |
| `gix-parallel` | `0.50.2` | `MIT OR Apache-2.0` |
| `gix-path` | `0.14.2` | `MIT OR Apache-2.0` |
| `gix-pathspec` | `0.23.0` | `MIT OR Apache-2.0` |
| `gix-protocol` | `0.69.0` | `MIT OR Apache-2.0` |
| `gix-quote` | `0.10.2` | `MIT OR Apache-2.0` |
| `gix-ref` | `0.70.0` | `MIT OR Apache-2.0` |
| `gix-refspec` | `0.48.0` | `MIT OR Apache-2.0` |
| `gix-revision` | `0.53.0` | `MIT OR Apache-2.0` |
| `gix-revwalk` | `0.39.0` | `MIT OR Apache-2.0` |
| `gix-sec` | `0.17.0` | `MIT OR Apache-2.0` |
| `gix-shallow` | `0.16.0` | `MIT OR Apache-2.0` |
| `gix-status` | `0.38.0` | `MIT OR Apache-2.0` |
| `gix-submodule` | `0.37.0` | `MIT OR Apache-2.0` |
| `gix-tempfile` | `27.0.0` | `MIT OR Apache-2.0` |
| `gix-trace` | `0.3.2` | `MIT OR Apache-2.0` |
| `gix-transport` | `0.63.0` | `MIT OR Apache-2.0` |
| `gix-traverse` | `0.65.0` | `MIT OR Apache-2.0` |
| `gix-url` | `0.41.0` | `MIT OR Apache-2.0` |
| `gix-utils` | `0.5.3` | `MIT OR Apache-2.0` |
| `gix-validate` | `0.13.2` | `MIT OR Apache-2.0` |
| `gix-worktree` | `0.60.0` | `MIT OR Apache-2.0` |
| `gix-worktree-stream` | `0.40.0` | `MIT OR Apache-2.0` |
| `gix-zlib` | `0.4.1` | `MIT OR Apache-2.0` |
| `glob` | `0.3.4` | `MIT OR Apache-2.0` |
| `globset` | `0.4.22` | `Unlicense OR MIT` |
| `hashbrown` | `0.14.5` | `MIT OR Apache-2.0` |
| `hashbrown` | `0.15.5` | `MIT OR Apache-2.0` |
| `hashbrown` | `0.16.1` | `MIT OR Apache-2.0` |
| `hashbrown` | `0.17.2` | `MIT OR Apache-2.0` |
| `hashlink` | `0.10.0` | `MIT OR Apache-2.0` |
| `hashlink` | `0.11.1` | `MIT OR Apache-2.0` |
| `heck` | `0.5.0` | `MIT OR Apache-2.0` |
| `hkdf` | `0.12.4` | `MIT OR Apache-2.0` |
| `hmac` | `0.12.1` | `MIT OR Apache-2.0` |
| `indexmap` | `2.14.2` | `Apache-2.0 OR MIT` |
| `inout` | `0.1.4` | `MIT OR Apache-2.0` |
| `io-extras` | `0.19.1` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| `io-lifetimes` | `2.0.4` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| `io-lifetimes` | `3.0.2` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| `ipnet` | `2.12.3` | `MIT OR Apache-2.0` |
| `is_terminal_polyfill` | `1.70.2` | `MIT OR Apache-2.0` |
| `itoa` | `1.0.19` | `MIT OR Apache-2.0` |
| `jiff` | `1.1.0` | `Unlicense OR MIT` |
| `jiff-core` | `1.1.0` | `Unlicense OR MIT` |
| `jiff-static` | `1.1.0` | `Unlicense OR MIT` |
| `jiff-tzdb` | `1.0.0` | `Unlicense OR MIT` |
| `jiff-tzdb-platform` | `1.0.0` | `Unlicense OR MIT` |
| `js-sys` | `0.3.107` | `MIT OR Apache-2.0` |
| `jsonschema` | `0.64.1` | `MIT` |
| `jsonschema-regex` | `0.64.1` | `MIT` |
| `jsonschema-value` | `0.64.1` | `MIT` |
| `libc` | `0.2.191` | `MIT OR Apache-2.0` |
| `libsqlite3-sys` | `0.37.0` | `MIT` |
| `linux-raw-sys` | `0.12.1` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| `lock_api` | `0.4.14` | `MIT OR Apache-2.0` |
| `lock_api` | `0.5.0` | `MIT OR Apache-2.0` |
| `log` | `0.4.35` | `MIT OR Apache-2.0` |
| `maybe-owned` | `0.3.4` | `MIT OR Apache-2.0` |
| `memchr` | `2.8.4` | `Unlicense OR MIT` |
| `memmap2` | `0.9.12` | `MIT OR Apache-2.0` |
| `micromap` | `0.3.0` | `MIT` |
| `multiversion_no_op` | `1.0.0` | `Apache-2.0 OR MIT` |
| `nonempty` | `0.12.0` | `MIT` |
| `num-bigint` | `0.4.8` | `MIT OR Apache-2.0` |
| `num-cmp` | `0.1.0` | `MIT/Apache-2.0` |
| `num-conv` | `0.2.2` | `MIT OR Apache-2.0` |
| `num-integer` | `0.1.47` | `MIT OR Apache-2.0` |
| `num-traits` | `0.2.19` | `MIT OR Apache-2.0` |
| `once_cell` | `1.21.4` | `MIT OR Apache-2.0` |
| `once_cell_polyfill` | `1.70.2` | `MIT OR Apache-2.0` |
| `opaque-debug` | `0.3.1` | `MIT OR Apache-2.0` |
| `outref` | `0.5.2` | `MIT` |
| `parking_lot` | `0.12.5` | `MIT OR Apache-2.0` |
| `parking_lot` | `0.13.0` | `MIT OR Apache-2.0` |
| `parking_lot_core` | `0.10.0` | `MIT OR Apache-2.0` |
| `parking_lot_core` | `0.9.12` | `MIT OR Apache-2.0` |
| `percent-encoding` | `2.3.2` | `MIT OR Apache-2.0` |
| `pkg-config` | `0.3.34` | `MIT OR Apache-2.0` |
| `polyval` | `0.6.2` | `Apache-2.0 OR MIT` |
| `portable-atomic` | `1.15.0` | `Apache-2.0 OR MIT` |
| `portable-atomic-util` | `0.2.8` | `Apache-2.0 OR MIT` |
| `powerfmt` | `0.2.1` | `MIT OR Apache-2.0` |
| `ppv-lite86` | `0.2.21` | `MIT OR Apache-2.0` |
| `proc-macro2` | `1.0.107` | `MIT OR Apache-2.0` |
| `prodash` | `31.0.1` | `MIT` |
| `quote` | `1.0.47` | `MIT OR Apache-2.0` |
| `r-efi` | `5.3.0` | `MIT OR Apache-2.0 OR LGPL-2.1-or-later` |
| `r-efi` | `6.0.0` | `MIT OR Apache-2.0 OR LGPL-2.1-or-later` |
| `rand` | `0.9.5` | `MIT OR Apache-2.0` |
| `rand_chacha` | `0.9.0` | `MIT OR Apache-2.0` |
| `rand_core` | `0.6.4` | `MIT OR Apache-2.0` |
| `rand_core` | `0.9.5` | `MIT OR Apache-2.0` |
| `redox_syscall` | `0.5.18` | `MIT` |
| `redox_syscall` | `0.9.5` | `MIT` |
| `ref-cast` | `1.0.27` | `MIT OR Apache-2.0` |
| `ref-cast-impl` | `1.0.27` | `MIT OR Apache-2.0` |
| `referencing` | `0.64.1` | `MIT` |
| `regex` | `1.13.2` | `MIT OR Apache-2.0` |
| `regex-automata` | `0.4.19` | `MIT OR Apache-2.0` |
| `regex-syntax` | `0.8.12` | `MIT OR Apache-2.0` |
| `rsqlite-vfs` | `0.1.1` | `MIT` |
| `rusqlite` | `0.39.0` | `MIT` |
| `rustix` | `1.1.6` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| `rustix-linux-procfs` | `0.1.1` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| `rustversion` | `1.0.23` | `MIT OR Apache-2.0` |
| `same-file` | `1.0.6` | `Unlicense/MIT` |
| `scopeguard` | `1.2.0` | `MIT OR Apache-2.0` |
| `semver` | `1.0.28` | `MIT OR Apache-2.0` |
| `serde` | `1.0.229` | `MIT OR Apache-2.0` |
| `serde_core` | `1.0.229` | `MIT OR Apache-2.0` |
| `serde_derive` | `1.0.229` | `MIT OR Apache-2.0` |
| `serde_json` | `1.0.154` | `MIT OR Apache-2.0` |
| `serde_spanned` | `1.1.3` | `MIT OR Apache-2.0` |
| `sha1dc` | `0.1.5` | `MIT OR Apache-2.0` |
| `sha2` | `0.10.9` | `MIT OR Apache-2.0` |
| `shlex` | `2.0.1` | `MIT OR Apache-2.0` |
| `simdutf8` | `0.1.5` | `MIT OR Apache-2.0` |
| `smallvec` | `1.16.6` | `MIT OR Apache-2.0` |
| `sqlite-wasm-rs` | `0.5.5` | `MIT` |
| `strsim` | `0.11.1` | `MIT` |
| `strum` | `0.28.0` | `MIT` |
| `strum_macros` | `0.28.0` | `MIT` |
| `subtle` | `2.6.1` | `BSD-3-Clause` |
| `syn` | `2.0.119` | `MIT OR Apache-2.0` |
| `syn` | `3.0.10` | `MIT OR Apache-2.0` |
| `tempfile` | `3.27.0` | `MIT OR Apache-2.0` |
| `thiserror` | `2.0.21` | `MIT OR Apache-2.0` |
| `thiserror-impl` | `2.0.21` | `MIT OR Apache-2.0` |
| `time` | `0.3.55` | `MIT OR Apache-2.0` |
| `time-core` | `0.1.9` | `MIT OR Apache-2.0` |
| `time-macros` | `0.2.32` | `MIT OR Apache-2.0` |
| `tinyvec` | `1.13.3` | `Zlib OR Apache-2.0 OR MIT` |
| `toml` | `0.9.12+spec-1.1.0` | `MIT OR Apache-2.0` |
| `toml_datetime` | `0.7.5+spec-1.1.0` | `MIT OR Apache-2.0` |
| `toml_parser` | `1.1.7+spec-1.1.0` | `MIT OR Apache-2.0` |
| `toml_writer` | `1.2.0+spec-1.1.0` | `MIT OR Apache-2.0` |
| `typenum` | `1.20.1` | `MIT OR Apache-2.0` |
| `unicode-bom` | `2.0.3` | `Apache-2.0` |
| `unicode-general-category` | `1.1.0` | `Apache-2.0` |
| `unicode-ident` | `1.0.27` | `(MIT OR Apache-2.0) AND Unicode-3.0` |
| `unicode-normalization` | `0.1.26` | `(MIT OR Apache-2.0) AND Unicode-3.0` |
| `universal-hash` | `0.5.1` | `MIT OR Apache-2.0` |
| `utf8parse` | `0.2.2` | `Apache-2.0 OR MIT` |
| `uuid-simd` | `0.8.0` | `MIT` |
| `vcpkg` | `0.2.15` | `MIT/Apache-2.0` |
| `version_check` | `0.9.5` | `MIT/Apache-2.0` |
| `vsimd` | `0.8.0` | `MIT` |
| `walkdir` | `2.5.1` | `Unlicense/MIT` |
| `wasi` | `0.11.1+wasi-snapshot-preview1` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| `wasip2` | `1.0.4+wasi-0.2.12` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| `wasm-bindgen` | `0.2.130` | `MIT OR Apache-2.0` |
| `wasm-bindgen-macro` | `0.2.130` | `MIT OR Apache-2.0` |
| `wasm-bindgen-macro-support` | `0.2.130` | `MIT OR Apache-2.0` |
| `wasm-bindgen-shared` | `0.2.130` | `MIT OR Apache-2.0` |
| `winapi-util` | `0.1.11` | `Unlicense OR MIT` |
| `windows-link` | `0.101.0` | `MIT OR Apache-2.0` |
| `windows-link` | `0.2.1` | `MIT OR Apache-2.0` |
| `windows-sys` | `0.101.0` | `MIT OR Apache-2.0` |
| `windows-sys` | `0.61.2` | `MIT OR Apache-2.0` |
| `winnow` | `0.7.15` | `MIT` |
| `winnow` | `1.0.5` | `MIT` |
| `winreg` | `0.56.0` | `MIT` |
| `winx` | `0.36.5` | `Apache-2.0 WITH LLVM-exception` |
| `wit-bindgen` | `0.57.1` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| `yaml-rust2` | `0.10.4` | `MIT OR Apache-2.0` |
| `zerocopy` | `0.8.66` | `BSD-2-Clause OR Apache-2.0 OR MIT` |
| `zerocopy-derive` | `0.8.66` | `BSD-2-Clause OR Apache-2.0 OR MIT` |
| `zeroize` | `1.9.2` | `Apache-2.0 OR MIT` |
| `zeroize_derive` | `1.5.0` | `Apache-2.0 OR MIT` |
| `zlib-rs` | `0.6.9` | `Zlib` |
| `zmij` | `1.0.23` | `MIT` |

## Reproduce

Run from the repository root with Python 3.11+ and Cargo.

```sh
cargo metadata --format-version 1 --all-features --locked
python research/benchmarks/check_licenses.py --json
python research/benchmarks/check_licenses.py --write-report docs/THIRD_PARTY_LICENSES.md
python -m unittest discover -s research/benchmarks -p "test_*.py" -v
```
