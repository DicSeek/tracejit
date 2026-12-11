# tracejit

[English](README.md) | 简体中文

[![CI](https://github.com/DicSeek/tracejit/actions/workflows/ci.yml/badge.svg)](https://github.com/DicSeek/tracejit/actions/workflows/ci.yml)
[![License GPL-3.0-only](https://img.shields.io/badge/license-GPL--3.0--only-blue)](LICENSE)
[![Rust 1.95+](https://img.shields.io/badge/Rust-1.95%2B-orange)](https://www.rust-lang.org/)

`tracejit` 为 Rust 工作区和 GitHub Actions 工作流提供确定性只读检查。CLI 与默认 MCP
服务共用同一检查引擎。

## 构建与运行

使用 Rust 1.95 或更新版本，在仓库根目录运行。

```sh
cargo build --release --locked -p tracejit
./target/release/tracejit check --preset rust-personal
./target/release/tracejit check --preset ci
./target/release/tracejit list
```

Windows 上使用 `target\release\tracejit.exe`。通过 `check --workspace-root PATH`
检查其他仓库。`--json` 输出完整报告，`--verbose` 展开每项检查及其诊断。可重复使用
`--check ID` 指定检查项。

| 退出码 | 含义 |
| --- | --- |
| `0` | 没有规则失败；可能包含警告，报告会明确标出 |
| `1` | 至少一项启用的规则确认失败 |
| `2` | 配置无效或检查执行错误；与规则失败并存时优先返回 `2` |

## 仓库配置

`tracejit init` 在工作区根目录创建可选的 `.tracejit.toml`，并从 Cargo 清单读取 SPDX 许可证；无法识别时保留 GPL-3.0-only 默认值。使用 `tracejit init --migrate`
将 `.tracejit-ci.json` 中的 CI 设置和文本匹配规则复制到 TOML。
默认 `rust-personal` 包含 Cargo 锁文件与预检、工作区继承、依赖漂移、MSRV 一致性、
路径依赖的可发布性、发布元数据完整性、许可 SPDX 元数据和正文、CI 工作流是否存在、
触发器、`--locked` 和已配置的文本匹配规则。它还会标记含有私钥头、超出大小限制或文件名为
`.env` 的 Git 跟踪文件。`ci` 预设选择 `ci.*` 检查项，`release` 在 `rust-personal` 的
基础上增加 `git.clean_worktree`，要求 Git 工作区干净。`ci` 只运行 `ci.*` 检查。`--preset` 可覆盖配置文件中的预设，
`tracejit list` 列出全部 17 个检查 ID。

```toml
preset = "rust-personal"

[license]
spdx = "GPL-3.0-only"

[cargo]
require_lockfile = true
msrv_consistency = true
require_consistent_versions = true

[ci]
required_workflows = ["ci.yml"]
required_triggers = ["push", "pull_request"]
gate_scope_required_workflows = true
require_locked_flag = true

[[ci.rules]]
id = "locked-tests"
file = ".github/workflows/ci.yml"
contains = ["cargo test --locked"]
not_contains = ["continue-on-error: true"]

[checks]
disable = []
```

省略 `ci.required_workflows` 时会自动发现 `.github/workflows` 下的工作流。设置
`required_workflows = []` 时，存在任意一个已发现的工作流即可通过存在性检查。两种情况
都会对所有已发现的工作流检查触发器和 `--locked`。列表非空时，这两项检查只针对所列文件。
省略 `ci.required_triggers` 时默认要求 `push` 和 `pull_request`。设置
`required_triggers = []` 可清空触发器要求。
`ci.require_locked_flag` 默认要求工作流步骤中直接运行的 `cargo build`、`cargo test`
和 `cargo clippy` 命令使用 `--locked`。
包含 GitHub Actions 动态表达式的步骤仍会检查可识别的静态命令；无法分析的行会显示警告，不能据此视为完全验证。
`cargo.require_consistent_versions = false` 可关闭 workspace crate 统一版本策略。
JSON 每条结果提供 `status`、`passed` 和 `blocking`：警告的 `passed` 为 `false`、`blocking` 为 `false`，表示检查未能完整确认，但不会阻断命令。未支持正文的 SPDX 会给出人工核对警告。
报告顶层 `status` 和计数也区分通过、失败、警告、跳过与执行错误。执行错误不会伪装成规则失败，且在与规则失败并存时仍返回退出码 `2`。MCP 会对执行错误设置 `isError: true`。

设置 `ci.gate_scope_required_workflows = true` 后，原生 Gate 的触发器检查也限定在非空的
有效工作流列表内。本仓库用此设置将 `ci.yml` 作为正式 CI，`fuzz.yml` 每周定时运行，
也可手动触发。

每条 `[[ci.rules]]` 规则需要唯一的 `id` 和相对于工作区的 `file` 路径。`contains` 和
`not_contains` 分别列出必须出现和禁止出现的字面字符串，每条规则至少需提供一个。
`checks.disable` 让预设跳过列出的检查 ID，并禁止通过 `--check` 显式选择这些 ID。
需要保留有意提交的扫描样本时，可用有原因的路径豁免限定单个规则和路径；目前仅支持
`git.no_large_or_secret_files`：

```toml
[[checks.exceptions]]
check = "git.no_large_or_secret_files"
path = "tests/fixtures/private-key.txt"
reason = "用于测试密钥扫描器的样本"
```

`path` 是工作区相对路径 glob，不能越出工作区。豁免只跳过匹配的文件发现；其他文件照常检查。
详细 JSON 报告中的 `used_exceptions` 只列出本次实际生效的豁免。

`docs.readme_links` 检查 `README.md` 中的相对链接。`rust.leftovers` 检查生产 Rust 代码中的
`dbg!`、`todo!` 和 `unimplemented!`。两项检查均需显式选择。使用
`tracejit check --check docs.readme_links --check rust.leftovers` 单独运行这两项检查。

## 运行统计

`tracejit check`、原生 Gate、MCP 的 `tracejit_check` 工具和 `tracejit hook run` 每次运行
向本地 JSONL 追加一条记录。记录包含 UTC 时间戳、工作区路径、模式、来源、结果、耗时和失败的
检查 ID。写入失败时会输出警告，原检查结果照常返回。

Windows 默认使用 `%LOCALAPPDATA%\tracejit\runs.jsonl`。若不可用，依次使用
`$XDG_STATE_HOME/tracejit/runs.jsonl` 和 `$HOME/.local/state/tracejit/runs.jsonl`，其他平台
也按此顺序选用后两者。将 `TRACEJIT_STATS_PATH` 设为非空绝对路径可覆盖默认位置。
`tracejit stats` 汇总最近 30 天的运行记录，`--days N` 可选择 1 至 365 天的统计范围。

## Git pre-push hook

在 Git 工作区根目录运行 `tracejit hook install`。也可为各 hook 子命令指定
`--workspace-root PATH`。普通工作区和通过 `git worktree` 创建的关联工作区使用共享的
Git hooks 目录。若已配置 `core.hooksPath`，该路径必须指向同一目录，且不能经过符号链接。

推送时，Git 在本次推送所在的工作区运行 `tracejit hook run`。默认使用 `rust-personal`
预设；需要发布检查时可手动运行 `tracejit hook run --preset release`。失败会阻断推送，警告会展示但不阻断，并在本地统计中写入一条记录。仅当
`TRACEJIT_SKIP` 的值恰好为 `1` 时才跳过本次推送的检查，并记录 `skipped` 与原因代码
`TRACEJIT_SKIP`。

已有 v1 托管脚本需要显式运行 `tracejit hook upgrade`；升级只接受可验证的旧版 TraceJIT 脚本。
重复安装时，已有当前脚本逐字节一致即直接成功。`tracejit hook uninstall` 只删除完全匹配的
当前脚本并保留 hooks 目录。遇到用户 hook、修改过的托管 hook 或未知旧版本时，安装、升级和卸载都会拒绝操作。
脚本使用安装时 TraceJIT 可执行文件的绝对路径。

## MCP

`tracejit serve` 通过 stdio 提供 `tracejit_check`。传入绝对路径 `workspace_root`，可选参数
`checks` 为 `tracejit list` 所列的检查 ID 数组。运行 `tracejit init --mcp codex` 或
`tracejit init --mcp antigravity` 可输出对应客户端的配置片段。
参见 [Codex MCP 配置](docs/codex-mcp.toml)。

## 研究归档

通过 `--features experimental` 构建后可使用原有的 `run`、`inspect`、研究命令及 `jit_*`
工具。通过独立的构建目录可以同时保留两个版本。

```sh
cargo build --release --locked -p tracejit --features experimental --target-dir target/experimental
cargo test --workspace --all-features --locked
```

[基准测试说明](research/benchmarks/README.md)包含离线演示步骤。
[试点归档标签](https://github.com/DicSeek/tracejit/tree/research-pilot-2026-12)保留了
[试点结果](https://github.com/DicSeek/tracejit/tree/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06)。
[实验报告](docs/EXPERIMENTS_AND_FAILURES.md)记录了结果和失败案例。

参见[变更日志](CHANGELOG.md)、[质量检查与复现命令](docs/QUALITY.md)、
[交付测量](docs/PERSONAL_TOOL_DELIVERY.md)、[Cargo 支持范围](docs/CARGO_SUPPORT.md)和
[安全说明](docs/SECURITY.md)。

项目采用 [GPL-3.0-only](LICENSE) 许可。参见[第三方许可审计](docs/THIRD_PARTY_LICENSES.md)。
