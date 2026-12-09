# tracejit

[English](README.md) | 简体中文

[![CI](https://github.com/DicSeek/tracejit/actions/workflows/ci.yml/badge.svg)](https://github.com/DicSeek/tracejit/actions/workflows/ci.yml)
[![License GPL-3.0-only](https://img.shields.io/badge/license-GPL--3.0--only-blue)](LICENSE)
[![Rust 1.95+](https://img.shields.io/badge/Rust-1.95%2B-orange)](https://www.rust-lang.org/)

`tracejit` 是面向 Codex CLI 等编程智能体的仓库预检运行时，通过 MCP 提供带守卫检查的
确定性只读执行。目前支持执行两项已审计的原生 Rust 技能 `rust_workspace_preflight`
和 `repo_ci_compliance`。

技能的适用性或执行检查失败时，运行时按 fail-closed 原则中止该技能。技能接口排除
shell 执行和工作区修改，编译器拒绝任意工具调用图。实验性流程提供轨迹脱敏、加密
存储、限于已审计模板的演化以及自动隔离。

## 架构与工作区

```mermaid
flowchart TD
    Agent["编程智能体"] --> Execute["jit_execute"]
    Execute -.-> VM["只读 VM<br/>cap-std 文件读取与 gix Git 检查"]
    Execute --> Fast["fast_result"]
    Execute --> Fallback["fallback_required"]
    Execute --> Issued["deopt_issued"]
    Issued --> Resume["jit_resume_deopt"]
    Resume --> Host["宿主执行只读恢复"]
    Host --> Complete["jit_complete_deopt"]
    Complete --> Closed["recovery_closed"]
    Execute -.-> State[("SQLite<br/>票据、遥测与部署状态")]
    Resume -.-> State
    Complete -.-> State
```

即使策略检查未通过，`fast_result` 也会返回检查报告。`fallback_required` 表示宿主需从头
执行检查。逻辑检查点满足复用策略时，`deopt_issued` 会签发恢复票据。

| 工作区成员 | 职责 |
| --- | --- |
| [`tracejit-core`](crates/tracejit-core/) | 技能 IR、协议与恢复契约、密钥环和部署状态 |
| [`tracejit-vm`](crates/tracejit-vm/) | 原生技能执行、受限文件读取和工作区指纹 |
| [`tracejit-mcp`](crates/tracejit-mcp/) | stdio MCP 服务端、票据恢复和 SQLite 遥测 |
| [`tracejit-ingest`](crates/tracejit-ingest/) | 轨迹规范化、脱敏、切片建议和加密存储 |
| [`tracejit-compiler`](crates/tracejit-compiler/) | 已审计模板的编译、回放、审批和演化检查 |
| [`bins/tracejit`](bins/tracejit/) | CLI 和 MCP 服务端入口 |

## 构建与快速上手

使用 Rust 1.95 或更新版本，从仓库根目录构建。SQLite 随依赖一同构建。

```sh
cargo build --workspace --locked --release
cargo test --workspace --locked
```

Windows 的 release 二进制文件为 `target/release/tracejit.exe`，Unix 上为
`target/release/tracejit`。

| 内置技能 | 检查内容 |
| --- | --- |
| `rust_workspace_preflight` | Git 工作树状态、Cargo 成员的 glob 和排除项、版本与许可证继承、锁文件策略，以及声明的 path 和 Git 依赖 |
| `repo_ci_compliance` | GitHub Actions 工作流文件、必需的触发事件和字面文本规则 |

在 Unix 上运行两项检查并查看内置技能定义。

```sh
./target/release/tracejit run --skill rust_workspace_preflight --workspace-root . \
  --params '{"require_lockfile":true}'
./target/release/tracejit run --skill repo_ci_compliance --workspace-root . \
  --params '{"required_workflows":["ci.yml"],"required_triggers":["push","pull_request"],"rules":[]}'
./target/release/tracejit inspect
```

在 Windows PowerShell 中使用 `--%` 保留 JSON 引号。

```powershell
.\target\release\tracejit.exe --% run --skill rust_workspace_preflight --workspace-root . --params "{\"require_lockfile\":true}"
.\target\release\tracejit.exe --% run --skill repo_ci_compliance --workspace-root . --params "{\"required_workflows\":[\"ci.yml\"],\"required_triggers\":[\"push\",\"pull_request\"],\"rules\":[]}"
.\target\release\tracejit.exe inspect
```

完成 release 构建后，在安装了 Git 和 Python 3.11+ 的环境中运行
`python -B benchmarks/demo.py`，离线演示执行、恢复和模板生命周期。

## Codex CLI MCP 集成

将服务端配置加入 Codex CLI 的 `.codex/config.toml`，并将占位符替换成 release 二进制
文件的绝对路径。Windows 示例也演示了 `--data-dir` 的配置方法。
[MCP 配置示例](docs/codex-mcp.toml)

```toml
[mcp_servers.tracejit]
command = '/path/to/tracejit/target/release/tracejit'
args = ['serve']
```

`tracejit serve` 通过以换行分隔的 stdio JSON-RPC 提供 MCP `2025-06-18` 服务。

| MCP 工具 | 行为 |
| --- | --- |
| `jit_execute` | 根据 `skill_id`、绝对路径 `workspace_root` 和该技能的 `params` 执行内置技能 |
| `jit_resume_deopt` | 校验 `ticket_id`，记录的依赖仍一致时返回逻辑检查点和剩余目标 |
| `jit_complete_deopt` | 复验记录的依赖，并使用宿主上报的结果结算票据 |
| `jit_health` | 查询指定 `skill_id` 所有演化版本的持久化健康与隔离状态，在文本内容中返回 JSON 数组 |
| `jit_quarantine` | 持久隔离指定 `skill_id` 的演化版本 `version` |

每个 Codex 会话启动一个新的服务进程。票据绑定到 `initialize` 建立的会话、工作区
和技能。符合条件的恢复重试会返回缓存的已验证检查点。完成请求按规范序列化后，
相同的请求体可幂等重试。工具错误通过 `structuredContent.code` 返回稳定的错误码，
例如 `wrong_session`、`ticket_expired`、`invalid_state` 和 `conflicting_request`。

CLI 与 MCP 使用相同的数据目录即可共享 SQLite 状态、密钥和已存储的轨迹。显式指定的
`--data-dir` 优先于 `TRACEJIT_DATA_DIR`，最终选用的路径须为绝对路径。Windows 默认使用
`%LOCALAPPDATA%\tracejit`。Unix 在 `XDG_STATE_HOME` 为绝对路径时使用
`$XDG_STATE_HOME/tracejit`，否则使用 `$HOME/.local/state/tracejit`。用作默认路径
时，`LOCALAPPDATA` 和回退用的 `HOME` 均须为绝对路径。

## 轨迹导入、演化与隔离（实验性）

| 命令 | 用途 |
| --- | --- |
| `scan` | 规范化和脱敏轨迹或 Codex JSONL，并给出保守的切片建议。`--store` 还会保存加密轨迹。 |
| `traces` | 列出同一数据目录下尚未过期的轨迹摘要。 |
| `compile` | 使用已审计的原生模板回放同一任务族至少两份不同的成功轨迹，要求提供已审阅的参数契约和守卫反例。 |
| `approve` | 为已通过校验的候选记录具名审阅者的批准。 |
| `evolve` | 使用全部历史与新增样本重编译得到新的模板版本，可评估与训练样本互不重叠的留出变体。 |
| `activate` | 复验演化记录、回放和反例，并在取得具名批准后部署。 |
| `health` | 查看持久化的执行次数、降级率和演化版本状态。 |
| `quarantine` | 在共享数据目录中停用指定的演化版本。 |

加密存储采用 AES-256-GCM，密钥从当前安装实例的密钥环派生，默认 TTL 为 15 分钟。
仅允许执行已审计的原生模板。能力扩张会导致激活被拒绝。演化版本达到配置的最小样本
数且降级率达到阈值时会被自动隔离。后续执行会选择仍处于激活状态的最新版本，或回退
到内置的 v1。

## 安全与信任边界

- `cap-std` 的目录句柄将 VM 的文件读取限制在工作区内。`gix` 单独发现和检查 Git
  工作树，检查状态时可能调用受信任 Git 配置中的外部过滤器。SQLite 打开配置的本地
  存储，密钥环使用独立于数据库的私有文件存放密钥。这些措施不提供操作系统级沙箱。
- VM 限制单个文件大小为 4 MiB，遇到路径穿越、符号链接逃逸等不安全路径时封闭失败。
  VM 拒绝直接读取符号链接文件，发现文件时也不会进入符号链接目录。
- 恢复过程复验记录的文件读取、glob 匹配结果和 Git 跟踪文件的状态。检查与使用之间
  仍存在 TOCTOU 时间窗口。宿主在恢复期间须保持只读。
- `RecoveryClosed` 记录协议结算。任务是否成功须根据宿主的结果单独核验。宿主上报的
  `oracle_validated` 只有在外部基准测试的独立校验器实际验证结果后才有意义。
- 轮换 HMAC 密钥前，应先结算或放弃未完成的票据。轮换会保留历史密钥。票据绑定的
  密钥不可用时，复验会封闭失败。

## 试点结果与文档

2026 年 12 月的 Codex 试点在每个适用的用例与实验组组合中运行 `N=5` 次（2 次冷运行加
3 次暖运行）。归档保留了 110 个 Gate 1 样本，其中 6 个失败，以及用于 Gate 2 和
Gate 3 的 6 份真实 Codex rollout。

- Guard 测试套件在 12 个正常变体中记录了 0 次误降级，在 11 次故障注入中记录了
  0 次静默错误结果。
- 正式协议要求 `N=20`，Gate 1 的状态为 `pilot_insufficient_n`。Gate 2 和 Gate 3
  均为 `failed`，审批记录均缺少人工签认。Gate 2 的语料标签也缺少人工复核。试点
  验证了两个已审计模板的规范化回放和演化流程。
- 小规模工作区的快路径 Token 节省尚未得到证实。本次试点中，多轮检查点恢复的
  净 Token 节省为负。

| 文档 | 参考资料 |
| --- | --- |
| 试点方法、结果和失败案例 | [实验报告](docs/EXPERIMENTS_AND_FAILURES.md) · [试点摘要](benchmarks/results/pilot-2026-12-06/summary.md) |
| 运行时与支持契约 | [架构](docs/ARCHITECTURE.md) · [Cargo 支持范围](docs/CARGO_SUPPORT.md) · [安全](docs/SECURITY.md) |
| 工程与交付 | [交付报告](docs/DELIVERY.md) · [工程规格](tracejit-final-engineering-spec.md) |

## 开发与许可证

CI 在 Windows 和 Ubuntu 上使用 Rust 1.95.0 和 Python 3.11 运行以下检查。请使用
Bash 展开 Python 文件的 glob。[CI 工作流](.github/workflows/ci.yml)

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo build --release -p tracejit --locked
python -m py_compile benchmarks/*.py
python -B benchmarks/check_licenses.py
python -B -m unittest discover -s benchmarks -p "test_*.py" -v
```

本项目采用仅限第 3 版的 GNU GPL（`GPL-3.0-only`）。
[项目许可证](LICENSE) · [第三方许可证审计](docs/THIRD_PARTY_LICENSES.md)
