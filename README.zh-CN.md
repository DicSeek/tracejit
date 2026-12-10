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
cargo build --release --locked
./target/release/tracejit check
./target/release/tracejit list
```

Windows 上使用 `target\release\tracejit.exe`。通过 `check --workspace-root PATH`
检查其他仓库。`--json` 输出完整报告，`--verbose` 展开每项检查及其诊断。可重复使用
`--check ID` 指定检查项。

| 退出码 | 含义 |
| --- | --- |
| `0` | 所选检查全部通过 |
| `1` | 至少一项检查失败 |
| `2` | 配置无效或引擎无法检查输入 |

## 仓库配置

`tracejit init` 在工作区根目录创建可选的 `.tracejit.toml`。使用 `tracejit init --migrate`
将 `.tracejit-ci.json` 中的 CI 设置和文本匹配规则复制到 TOML。
默认预设 `rust-personal` 检查 Cargo 工作区元数据、依赖、锁文件、GPL-3.0-only 许可声明，
以及 GitHub Actions 工作流的 `push` 和 `pull_request` 触发器。`ci.required_workflows`
未设置时自动发现工作流。`ci` 预设只运行工作流检查，`release` 预设还要求 Git 工作区干净。
`--preset` 可覆盖配置文件中的预设。

```toml
preset = "rust-personal"

[license]
spdx = "GPL-3.0-only"

[cargo]
require_lockfile = true

[ci]
required_workflows = ["ci.yml"]
required_triggers = ["push", "pull_request"]

[checks]
disable = []
```

`tracejit stats` 汇总最近 30 天的本地运行记录。使用 `--days N` 可选择 1 至 365 天的
统计范围。将 `TRACEJIT_STATS_PATH` 设为绝对路径可指定其他历史记录文件。

## Git pre-push hook

在 Git 工作区根目录运行 `tracejit hook install`。也可为各 hook 子命令指定
`--workspace-root PATH`。普通工作区和通过 `git worktree` 创建的关联工作区使用共享的
Git hooks 目录。若已配置 `core.hooksPath`，该路径必须指向同一目录，且不能经过符号链接。

推送时，Git 在本次推送所在的工作区运行 `tracejit hook run`。该命令使用 `release`
预设，沿用 `tracejit check` 的退出码，并在本地统计中写入一条记录。为单次推送设置
`TRACEJIT_SKIP=1` 可跳过检查并记录本次跳过。

重复安装时，已有脚本逐字节一致即直接成功。`tracejit hook uninstall` 只删除完全匹配的
脚本并保留 hooks 目录。两个命令遇到已有的用户 hook 或修改过的托管 hook 时都会拒绝操作。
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

参见[交付测量](docs/PERSONAL_TOOL_DELIVERY.md)、[Cargo 支持范围](docs/CARGO_SUPPORT.md)和
[安全说明](docs/SECURITY.md)。

项目采用 [GPL-3.0-only](LICENSE) 许可。参见[第三方许可审计](docs/THIRD_PARTY_LICENSES.md)。
