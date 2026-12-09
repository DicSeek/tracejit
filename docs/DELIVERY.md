# tracejit 工程项目交付书

## 1. 文档元信息与执行摘要

| 项目 | 交付基线 |
| --- | --- |
| 项目名称 | `tracejit` |
| 候选发布版本 | `v0.1.0`，对应 Workspace 版本 `0.1.0` |
| 交付日期 | `2026-12-06` |
| 仓库路径与本地分支 | `D:\codex\tracejit`，`main` |
| 开源协议 | `GPL-3.0-only`，GNU GPL 第 3 版 |
| 文档状态 | 供项目维护者审阅与签收 |

版本与许可声明见 [`Cargo.toml`][cargo]、[`LICENSE`][license] 和 [`README.md`][readme]。提交信息及完整哈希来自本地 `git log --oneline` 和 `git log -3 --format='%H %s'`，按从新到旧排列。

| 完整 Commit Hash | 提交信息 | 在交付中的用途 |
| --- | --- | --- |
| `f6a9be1857b6e4ce6faf0875f99a04bba38b39c3` | `docs(benchmarks): archive Gate 1-3 pilot results, reproducible demo, and failure cases` | 当前 `HEAD`，交付书所依据的工程与实验归档基线 |
| `43775e096149df57309db6fff04a0aeda3fa5c36` | `fix(mcp): align tools/list with MCP 2025-06-18 and add Gate 1-3 benchmark harness` | Pilot 冻结运行基线，见 [`protocol_snapshot.json`][snapshot] 的 `commit` |
| `c94b51bda0a2997689699bd04033bc54ee9313b0` | `chore: initialize tracejit repository with GPL-3.0-only license audit` | 工程初始化及许可审计基线 |

**工程开发与开源发布收口已完工。** 本地候选版本已具备 [工程规格 §11][spec] 的全部六项发布前交付资产。两项原生只读技能、受控降级、自动化验证、实验原始记录、适用边界和许可审计均有仓库证据。远端 CI、推送与版本标签由维护者在审阅后决定。

**Gate 1–3 已取得支持 Pivot 的实验依据，三项门禁均未正式通过。** Gate 1 是每个适用用例与对照组合 `N=5` 的 Pilot，正式协议要求至少 `N=20`。已测范围内，原生技能保持确定性正确，Guard 故障集零静默错误。小工作区上的 Codex 固定上下文开销限制了快路径 Token 收益，多轮 MCP 检查点恢复的 Token 和端到端耗时降幅均为 `-45.3%`。Gate 2 和 Gate 3 完成六份真实 rollout 的采集验证及各自登记的机制验证。Gate 2 的 `human_labels_reviewed=false`，Gate 2 和 Gate 3 均为 `human_approval_attested=false`，两者正式状态均为 `failed`。见 [`summary.json`][summary]、[`guard_report.json`][guard]、[`gate2_report.json`][gate2] 和 [`gate3_report.json`][gate3]。

## 2. 发布硬标准验收矩阵

验收条目按 [`tracejit-final-engineering-spec.md` §11][spec] 的原顺序列出。状态依据当前提交中的资产、测试源码及归档结果。复现命令见第 8 节。

| §11 发布前硬标准 | 仓库证据 | 验证方式 | 工程验收状态 |
| --- | --- | --- | --- |
| 两个可复现的真实任务及公开实验协议 | [`README.md`][readme]、[`case_builders.py`][cases]、[`PROTOCOL.md`][p1]、[`GATE2_PROTOCOL.md`][p2]、[`GATE3_PROTOCOL.md`][p3] | 运行 Cargo 发版预检和 GitHub Actions 合规审计，对照任务输入、固定夹具、预注册对照和 Oracle 输出。两类真实 Codex 工具交互可从 [Cargo MCP 记录][cargomcp] 和 [CI MCP 记录][cimcp] 复核 | 达标 |
| 正常、异常、超时、断连、重试和权限测试 | [`skills.rs`][vmtests]、[`recovery.rs`][recovery]、[`private_fs.rs`][privatefs]、[`run_guard_suite.py`][guardscript]、[`test_harness.py`][pyharness]、[超时样本][timeout] | 复核正常与业务异常输入、失效与超时后的重试、断连重连、越权路径及 ACL 测试；对照归档故障记录和真实运行超时行 | 达标 |
| 快路径、恢复路径和 Guard 质量的原始结果 | [`samples.jsonl`][samples]、[`guard_report.json`][guard]、[`summary.json`][summary] | 从样本的状态、Oracle 与耗时字段复核快路径和恢复结果，从 Guard 报告复核误 Deopt 和静默错误；运行成本汇总脚本重算 | 达标，原始证据齐备 |
| 安全边界、已知限制、失败案例与适用任务说明 | [`SECURITY.md`][security]、[`CARGO_SUPPORT.md`][support]、[`EXPERIMENTS_AND_FAILURES.md`][failures]、[`README.md`][readme] | 核对文件能力、会话绑定、存储权限、Cargo 子集及失败案例的记录和证据索引 | 达标 |
| 可复现 Benchmark、架构文档和演示 | [`research/benchmarks/README.md`][benchreadme]、[`ARCHITECTURE.md`][architecture]、[`oracle.py`][oracle]、[`demo.py`][demo] | 构建锁定二进制后运行零网络演示，使用独立输出目录复现 Guard 和历史汇总，按冻结协议采集真实运行 | 达标 |
| `GPL-3.0-only` 许可文件及依赖许可检查 | [`LICENSE`][license]、[`Cargo.toml`][cargo]、[`Cargo.lock`][lock]、[`THIRD_PARTY_LICENSES.md`][thirdparty]、[`check_licenses.py`][licensecheck] | 核对许可正文规范化摘要、Workspace 声明和锁定清单，逐包验证兼容许可路径与许可证表达式分布 | 达标 |

## 3. 系统架构与交付资产

Workspace 的六个成员以根 [`Cargo.toml`][cargo] 为准。构建要求 Rust `1.95` 或更新版本，Rust edition 为 `2024`，依赖由 [`Cargo.lock`][lock] 锁定。支持 Windows 与 Unix，SQLite 随依赖构建。组件职责见各成员清单和 [`ARCHITECTURE.md`][architecture]。

| 成员 | 形态与职责 |
| --- | --- |
| [`tracejit-core`](../crates/tracejit-core/Cargo.toml) | 库。定义可审计的 `SkillIR`、Guard、能力声明、结果与协议类型、恢复契约，提供密钥环及私有文件权限基础设施 |
| [`tracejit-vm`](../crates/tracejit-vm/Cargo.toml) | 库。执行两个静态原生技能，实施只读文件访问、Cargo 与 CI 业务检查、环境指纹和版本选择 |
| [`tracejit-mcp`](../crates/tracejit-mcp/Cargo.toml) | 库。提供 stdio MCP 服务、ticket 生命周期、重验、脱敏遥测及 SQLite 持久化 |
| [`tracejit-ingest`](../crates/tracejit-ingest/Cargo.toml) | 库。规范化 Codex JSONL 和已定义的轨迹 DTO，递归脱敏、分类能力、生成保守切片建议并管理 `TraceVault` |
| [`tracejit-compiler`](../crates/tracejit-compiler/Cargo.toml) | 库。将符合契约的轨迹映射到已审计原生模板，执行精确回放、Guard 反例、显式审批、全量演化重编译和激活复验 |
| [`tracejit`](../bins/tracejit/Cargo.toml) | 可执行程序。`run`、`inspect`、`serve` 提供本地和 MCP 入口，`scan`、`traces`、`compile`、`approve`、`evolve`、`activate`、`health`、`quarantine` 提供轨迹与版本生命周期管理。另有 `ticket`、`resume`、`complete`、`telemetry`、`rotate-key` 运维命令 |

| 交付资产 | 用途与证据 |
| --- | --- |
| Benchmark 定义与对照 | [`schema.json`][schema] 定义样本格式，[`case_builders.py`][cases] 生成固定案例，[`baseline_b.py`][baselineb] 提供人工等效基线，[`oracle.py`][oracle] 独立校验任务结论 |
| 采集、测量与汇总 | [`run_gate1.py`][run1]、[`run_guard_suite.py`][guardscript] 和 [`run_gate2_gate3.py`][run23] 采集与评分，[`mcp_timing_proxy.py`][proxy] 记录 MCP 往返，[`compute_cost_model.py`][cost] 汇总门禁和摊销 |
| 实验归档与离线演示 | [`benchmarks/results/pilot-2026-12-06/`](https://github.com/DicSeek/tracejit/tree/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/) 保存协议快照、样本、脱敏 rollout、扫描和回放证据。[`demo.py`][demo] 使用可丢弃本地夹具演示运行时和编译与演化机制 |
| 文档、配置与合规 | [`README.md`][readme]、[`ARCHITECTURE.md`][architecture]、[`SECURITY.md`][security]、[`CARGO_SUPPORT.md`][support]、[`EXPERIMENTS_AND_FAILURES.md`][failures]、[`codex-mcp.toml`][mcpconfig]、[CI 工作流][ci]及许可审计 |

## 4. 核心功能、安全模型与支持边界

### 4.1 原生只读任务与结果契约

| 技能 | 支持的任务 | 业务判定与适用边界 |
| --- | --- | --- |
| `rust_workspace_preflight` | 读取 Git 工作树信息、根与成员 `Cargo.toml` 及 `Cargo.lock`，生成发版预检报告 | 支持 workspace 成员 glob 与 exclude、版本与许可继承、普通/开发/构建/目标特定及重命名依赖、声明的本地 path 和 git 依赖、锁文件 registry semver 检查。业务检查覆盖版本、许可证、锁文件、Git 状态与外部依赖发现。语法错误、空虚拟 Workspace、不安全模式、歧义来源、继承依赖来源覆盖等触发 Deopt；特性激活、新依赖图解析和目标可用性由 Cargo 负责。见 [`CARGO_SUPPORT.md`][support] |
| `repo_ci_compliance` | 发现 `.github/workflows` 中的 GitHub Actions 工作流，检查 YAML 根映射、触发事件和声明式字面文本规则 | 缺少工作流或触发事件可以用 `fast_result` 正确报告业务失败。无效 YAML 可触发显式降级。技能只读取配置及规则指向的受限文件；工作流执行、任意表达式求值与 CI 作业结果不在其能力范围内。见 [`ARCHITECTURE.md`][architecture] 与 [`skills.rs`][vmtests] |

两项技能以可审计、可版本化的 `SkillIR` 描述输入输出、读取声明、检查和权限，实际执行由原生模板完成。输入适用且报告生成成功时返回 `fast_result`，报告仍可包含业务失败。适用性不足返回 `fallback_required`，达到价值阈值的中后段检查点可签发 `deopt_issued`。运行故障、无效参数和能力不足分别使用 `execution_error`、`invalid_params`、`capability_denied`。Guard 的零静默错误结论限定于第 6 节登记故障。见 [工程规格 §4][spec]、[`ARCHITECTURE.md`][architecture] 和 [`guard_report.json`][guard]。

### 4.2 MCP 恢复与持久化

MCP 使用 `2025-06-18` 协议，在 stdio 上传输换行分隔的 JSON-RPC。恢复主链是 `jit_execute → jit_resume_deopt → 宿主只读恢复 → jit_complete_deopt`。早期或低价值 Deopt 直接交还宿主；Cargo 中后段检查点策略要求已完成至少 3 步、读取至少 `1 KiB`、涉及至少 2 个文件且有剩余目标。默认 ticket TTL 为 `15` 分钟。`jit_health` 和 `jit_quarantine` 管理演化版本状态，`jit_health` 的数组结果位于 MCP 文本内容。见 [`README.md`][readme]、[`ARCHITECTURE.md`][architecture]、[`PROTOCOL.md`][p1] 和 [`server.rs`][mcpserver]。

不透明 ticket 使用 128 位安全随机值，绑定工作区、技能和 `initialize` 建立的 MCP 会话。SQLite 条件更新保护状态转换；成功 `resume` 的已验证响应缓存供同会话超时重试，`complete` 只对相同请求体幂等。两次校验覆盖已记录读取、glob 与 Git 状态，并使用带密钥的指纹。漂移则判废，过期则清理关联检查点；断连后新会话须重新签发 ticket。`RecoveryClosed` 仅表示协议结算，宿主结果另行记录，任务正确率以外部 Oracle 为准。激活、健康计数和隔离持久化于所选数据目录，CLI 与 MCP 使用同一目录时可跨进程观察。见 [工程规格 §5][spec]、[`ARCHITECTURE.md`][architecture]、[`recovery.rs`][recovery] 和 [`lifecycle.rs`][mcplife]。

### 4.3 文件权限、轨迹与审批

VM 以 `cap-std` 工作区目录句柄实施相对 UTF-8 路径访问、有限遍历、符号链接拒绝及每文件 `4 MiB` 上限。`gix` 独立验证 Git 工作树根，SQLite 与密钥环使用单独的数据路径。原生技能的能力限于只读算子，编译与演化无法引入任意工具图、进程、网络、写操作或 `SemanticHole`。SQLite 的状态写入发生于配置的数据目录。文件与进程隔离仍由操作系统和宿主承担；恢复重验存在 TOCTOU 窗口。见 [`SECURITY.md`][security]、[`ARCHITECTURE.md`][architecture] 和 [工程规格 §6][spec]。

轨迹进入处理或存储前递归脱敏。`scan --store` 显式启用加密持久化，使用安装级密钥环经不同用途的 HKDF-SHA256 派生 AES-256-GCM 密钥，每条轨迹使用新的 96 位 nonce，认证轨迹 ID、密钥 ID 和到期时间。密钥由当前用户 DACL 或 Unix 目录 `0700`、密钥文件 `0600` 保护。Vault 默认 TTL 为 `15` 分钟，上限 `24` 小时，访问时过滤和尝试清理过期信封，保留历史轮换密钥。自由文本和 `params` 仍可能携带敏感信息，脱敏和删除只能降低泄露及残留风险。见 [`SECURITY.md`][security]、[`vault.rs`][vault] 和 [`private_fs.rs`][privatefs]。

`compile` 要求同族不同轨迹、已审阅参数契约及 Guard 反例。`approve` 记录命名审批。`evolve` 全量重编译历史与新增样本，`activate` 复验样本、反例、Schema、能力差异和未见变体；篡改、回归失败和能力扩张均拒绝激活。持续监测按策略隔离异常演化版本，运行时切换到剩余可用版本。见 [`ARCHITECTURE.md`][architecture]、[`GATE2_PROTOCOL.md`][p2] 和 [`GATE3_PROTOCOL.md`][p3]。

## 5. 质量验证与自动化测试报告

基线中有 **44 项 Rust 测试定义**和 **18 项 Python `unittest` 测试定义**。下表计数来自所列源码的 `#[test]` 与 `test_*` 方法。`tracejit-core` 的一项测试受 Windows 条件编译约束。本次交付核对使用测试源码和归档结果，完整套件可按第 8 节复跑。

| Rust 模块 | 测试数 | 计数来源与覆盖 |
| --- | ---: | --- |
| `tracejit-core` | 1 | [`private_fs.rs`][privatefs] 1 项，Windows 当前用户 DACL 与子项继承 |
| `tracejit-vm` | 9 | [`skills.rs`][vmtests] 9 项，Cargo 继承、glob、锁文件与降级，CI 业务判定，路径与符号链接边界 |
| `tracejit-mcp` | 14 | [`recovery.rs`][recovery] 9 项，stdio、会话、过期、重验、幂等、重开与并发；[`lifecycle.rs`][mcplife] 3 项，激活与隔离持久化；[`security.rs`][mcpsecurity] 2 项，密钥轮换与失败清理 |
| `tracejit-ingest` | 8 | [`ingest.rs`][ingesttests] 5 项，脱敏、依赖保留、命令归类与坏输入；[`vault.rs`][vault] 3 项，Vault 重开、过期、坏信封和会话密钥 |
| `tracejit-compiler` | 6 | [`compiler.rs`][compilertests] 2 项，模板编译、回放和审批校验；[`evolution.rs`][evolutiontests] 4 项，重编译、回归、权限、篡改与版本状态 |
| `tracejit` CLI | 6 | [`cli_vault.rs`][clivault] 5 项，跨进程、并发与轮换存储；[`cli_lifecycle.rs`][clilife] 1 项，独立调用的激活、健康、隔离与种子回退 |
| **合计** | **44** | 以上是基线源码计数 |

| Python 模块 | 测试数 | 计数来源与覆盖 |
| --- | ---: | --- |
| [`test_oracle.py`][pyoracle] | 5 | 仓库和夹具真值、错误业务结论、遗漏或伪造成员、篡改工作流 |
| [`test_harness.py`][pyharness] | 8 | 固定用例与正常变体、Guard 套件、MCP 透传计时与工具 Schema、Pilot 与失败计量、Token 计数及离线 Demo |
| [`test_check_licenses.py`][pylicenses] | 5 | 合法与不兼容许可路径、格式错误、Python 导入扫描、当前仓库许可检查 |
| **合计** | **18** | 以上是基线源码计数 |

[`.github/workflows/ci.yml`][ci] 对 `push`、`pull_request` 在 `windows-latest` 和 `ubuntu-latest` 运行，固定 Rust `1.95.0`（`rustfmt`、`clippy`）和 Python `3.11`。检查依次包括 `cargo fmt --all --check`、Clippy `-D warnings`、锁定 Workspace 测试、锁定 release 构建、Python 语法编译、许可检查及 `unittest`。本次签收资料未包含远端 CI 运行记录。完整本地复现命令见第 8 节。

## 6. Gate 1–3 科学实验、成本模型与失败档案

### 6.1 Gate 1 Pilot 及 Guard

冻结环境为 Pilot 提交 `43775e096149df57309db6fff04a0aeda3fa5c36`、`codex-cli 0.173.0`、provider `magpie`、模型 `xingchiapi/gpt-6.1-sol`、reasoning effort `xhigh`、`Windows-11-10.0.22631-SP0`、Python `3.13.0`、Rust `1.100.0`。CPU 标识以及 32 个逻辑 CPU、提示词、工具集合、随机种子 `19431`、并发 `5`、脚本摘要均记录在 [`protocol_snapshot.json`][snapshot]。Cold 使用新夹具及隔离 Store，Warm 预读并预热 MCP Store，两者均启新 Codex 会话。provider 侧缓存状态通过 cached input tokens 记录。

每个适用的用例 × arm 为 `N=5`（`2 cold + 3 warm`）。七个用例分别运行原生 Codex（Baseline A）、人工等效脚本（Baseline B）和 Codex + tracejit（System）；`cargo_late_deopt` 另设 `recovery_no_checkpoint`，采用同一 MCP 入口后由宿主从头审计。原始归档共 **110 个样本、6 个失败、44 个冷暖分组**。Oracle 通过计数分别为 Baseline A `30/35`、Baseline B `35/35`、System `35/35`、无检查点恢复 `4/5`。System 内 `fast_result` 为 `25/25`，其余 `10/10` 测得正确端到端结论，其中 `5` 次直退、`5` 次签发 ticket。以上可从 [`samples.jsonl`][samples] 和 [`summary.json`][summary] 的 `groups`、`gate1`、`cost_model.operations` 复核。

下表按用例合并冷暖样本取中位数。Token 是输入与输出之和，缓存输入及推理输出分别是其中的子项。端到端耗时包含启动和宿主工作，耗时按归档精度显示至 `0.001 ms`。降幅为 `(对照 − System) / 对照`，负数表示 System 用量或耗时增加。Baseline B 无模型调用，Token 均为 `0`。数据来自 [`samples.jsonl`][samples] 逐 arm 重算、[`summary.json`][summary] 的门禁对照及 [实验报告的逐用例对照][failures]。

| 用例 | Oracle A / B / System | Token A → System | 耗时 A → System（ms） | 耗时 B（ms） | Token 降幅 vs A | 耗时降幅 vs A |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `cargo_healthy` | 5/5 · 5/5 · 5/5 | 82,661 → 82,614 | 81,684.703 → 66,402.078 | 170.988 | 0.1% | 18.7% |
| `cargo_business_failure` | 0/5 · 5/5 · 5/5 | 118,525 → 82,443 | 82,728.146 → 71,346.638 | 160.739 | 30.4% | 13.8% |
| `ci_healthy` | 5/5 · 5/5 · 5/5 | 53,819 → 81,979 | 75,841.271 → 54,489.558 | 107.881 | -52.3% | 28.2% |
| `ci_missing_workflow` | 5/5 · 5/5 · 5/5 | 80,998 → 82,054 | 69,021.721 → 54,946.495 | 108.093 | -1.3% | 20.4% |
| `ci_missing_trigger` | 5/5 · 5/5 · 5/5 | 80,662 → 82,058 | 50,246.794 → 56,953.582 | 107.197 | -1.7% | -13.3% |
| `cargo_late_deopt` | 5/5 · 5/5 · 5/5 | 83,171 → 202,652 | 95,411.021 → 178,657.020 | 174.543 | -143.7% | -87.2% |
| `ci_invalid_yaml` | 5/5 · 5/5 · 5/5 | 53,547 → 109,267 | 38,802.145 → 65,148.682 | 108.512 | -104.1% | -67.9% |

| 恢复对照 | Oracle 对照 / System | Token 中位数 | 端到端中位数 | Token / 耗时降幅 |
| --- | --- | --- | --- | --- |
| `cargo_late_deopt` 多轮 MCP 检查点 vs 无检查点 | 4/5 · 5/5 | 139,501 → 202,652 | 122,983.617 → 178,657.020 ms | **-45.3% / -45.3%** |
| 全部 Deopt vs 原生 Codex 从头审计，含 CI 无效 YAML 直接回退 | 10/10 · 10/10 | 67,025.5 → 167,853 | 61,887.889 → 107,856.239 ms | **-150.4% / -74.3%** |

`summary.json` 的 `gate1.checkpoint_recovery.relative_reduction` 原值分别为 `-0.4526920953971656`（Token）和 `-0.4526895831130258`（耗时）。对照保留一条用量缺失的超时行，`all_usage_available=false`，行内的 `tokens=0` 为缺失时的记录值。恢复收益结论适用于此 Pilot，样本规模与用量缺失限制了更广泛的因果解释。见 [`summary.json`][summary]、[`samples.jsonl` 第 110 行][timeout] 和 [`run_gate1.py`][run1]。

| System 路径 | 样本 | 端到端 Token 中位数 | 端到端 ms | VM ms | 常规 MCP ms | Recovery ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 快路径 | 25 | 82,095 | 57,741.088 | 106.921 | 37.414 | 0.000 |
| 全部 Deopt | 10 | 167,853 | 107,856.239 | 96.228 | 47.168 | 13.580 |

独立 `tracejit run` 的 VM 墙钟时间包含进程启动及 Store 初始化。常规 MCP 和 `resume`/`complete` 往返分开记录，Recovery 列只计这两项往返。表内中位数来自 [`summary.json`][summary] 的 `cost_model.operations`，每组 IQR、最小和最大值见同文件的 `groups` 和 [`summary.md`][summarymd]。逐样本核对发现，[失败档案][failures] 的 `cargo_business_failure / system / warm` 行把 `37.414 ms` 同时列为 MCP 和 Recovery。对应 JSON 的 Recovery 中位数及三条原始暖样本均为 `0 ms`，`37.414 ms` 属于 MCP。

| 预注册要求 | 实测与门禁状态 |
| --- | --- |
| 每个适用组至少 `N=20`，其中 `5 cold + 15 warm` | 实际各组 `N=5`，`gate1.status=pilot_insufficient_n`，`gate1.passed=false` |
| 快路径端到端 Token 至少降低 `50%`，耗时至少降低 `30%`，任务成功率维持或提升 | 各用例的 System 成功率不低于 Baseline A。快路径最大的 Token 降幅为 `30.4%`，最大的耗时降幅为 `28.2%`。`fast_threshold_met=false` |
| 中后段检查点恢复 Token 至少降低 `25%` | 检查点恢复实测为负收益，`recovery_threshold_met=false` |
| 正常变体误 Deopt 率不高于 `10%`，登记故障零静默错误 | 12 个正常变体（Cargo、CI 各 6 个）均经 Oracle 校验返回 `fast_result`，误 Deopt `0/12`（`0%`）。5 个文件/参数故障及 6 个 ticket 故障均命中预期，静默错误 `0/11`，`complete_coverage=true`、`guard_threshold_met=true` |

预注册阈值见 [`PROTOCOL.md`][p1] 与 [工程规格 §10.3][spec]，结果见 [`summary.json`][summary]、[`guard_report.json`][guard] 及 [`run_guard_suite.py`][guardscript]。

### 6.2 摊销成本与盈亏平衡

`Total(N) = Compile + Review + TuneAndMaintain(N) + N × [(1 − Pdeopt) × Fast + Pdeopt × Deopt]`

模型以时间等效毫秒计量，人工每分钟折算 `60,000 ms`。归档模型的摊销期取 `N=20`，实验每组实采仍为 `N=5`。由 System 的 `10/35` 次 Deopt 得 `Pdeopt=0.2857142857142857`，包含直退与签发 ticket；观测端到端 `Fast=57,741.088 ms`、`Deopt=107,856.239 ms`，混合单次执行的模型值 `72,059.703 ms`。Deopt 含观察到的重验、宿主恢复、额外调用及重试，两族实测编译耗时合计 `260.687 ms`。归档声明的人工输入为 System 审阅 `30` 分钟、初始调优 `15` 分钟、每百次维护 `10` 分钟，Baseline B 实现 `120` 分钟、审阅 `30` 分钟、每百次维护 `10` 分钟。人工输入是模型假设，实际工时待测量。见 [`summary.json`][summary] 的 `cost_model` 和 [`compute_cost_model.py`][cost]。

| 路径 | 跨该 arm 的启动与执行中位数（ms）或 System 混合单次模型值 | `Total(20)`（时间等效 ms） | System 相对该基线的持续盈亏平衡 |
| --- | ---: | ---: | --- |
| System | 72,059.703 | 4,261,454.738 | — |
| Baseline A | 70,392.698 | 1,407,853.962 | `no_sustained_break_even`，没有使 System 成本不高于 A 的正整数 `N` |
| Baseline B | 131.436 | 9,122,628.718 | `no_sustained_break_even`，System 仅在 `1 ≤ N ≤ 87` 时成本不高于 B |

相对 B 的短期区间来自较低的初始投入，模型中 System 的单次边际成本更高。实际部署的调用分布、Deopt 比例和人工维护成本会改变该区间。全部数值与盈亏平衡状态可从 [`summary.json`][summary] 的 `cost_model.baselines` 追溯。

### 6.3 Gate 2 真实轨迹、切片与模板回放

[`capture_manifest.json`][captures] 对应六份脱敏真实 Codex rollout。语料包含四份正常读取（`cargo_healthy`、`cargo_normal_1`、`ci_healthy`、`ci_normal_1`）、`failed_shell_read` 和 `high_risk_shell` 各一份。[`gate2_report.json`][gate2] 的 `complete_corpus=true`，六份原始轨迹均被 `scan` 保守拒编。两族的原始轨迹对和负例对因 `codex.unclassified` 缺少已审计模板而被 `compile` 拒绝。正向编译以四份真实 MCP 返回载荷的规范化版本作为证据。四份规范化输入及原始记录见 [采集目录][capturedir]。

| 验证项目 | 实测与证据 |
| --- | --- |
| 切片分类质量 | 冻结脚本标签下 TP `4`、FP `0`、FN `4`，Precision `100%`、Recall `50%`、误删率 `0%`。低风险提出 `4` 项删减且无误删，中、高风险各 `1` 个受保护步骤，高风险静默误删 `0`。`slice_gate_passed=true`，协议精度阈值 `90%`。见 [`gate2_report.json`][gate2] 的 `corpus.by_severity` 和 [`labels.json`][labels] |
| 原生模板及反例 | 两族各用两个不同参数的载荷完成 `2/2` 精确重放，跨参数验证 `2/2` 族。Cargo 的坏 TOML 与 CI 的路径越界、非法参数反例全部符合预期。编译实测 Cargo `182.180 ms`、CI `78.506 ms`，候选经夹具审批。见 [`gate2_report.json`][gate2] 的 `families` |
| 与 Baseline B 的局部对照 | 四个配对仓库各采一次且全部验证。只计本地原生 CLI 启动与只读审计，配对中位降幅原值 `0.45954870123093533`（`46.0%`，即耗时变化 `-46.0%`）。见 [`gate2_report.json`][gate2] 的 `baseline_b_startup` |
| 正式门禁 | **未正式通过**。`human_labels_reviewed=false`、`human_approval_attested=false`，`summary.json` 为 `gate2.status=failed`。脚本标签和 `Offline benchmark fixture` 审批验证机制，真人标签复核和候选命名签批仍待完成。见 [`evaluation_snapshot.json`][evaluation]、[`summary.json`][summary] 和 [`GATE2_PROTOCOL.md`][p2] |

### 6.4 Gate 3 演化、激活与隔离

[`gate3_report.json`][gate3] 的两族在同一真实 rollout 语料派生的正向规范化证据上完成 `v1 → v2` 全量重编译。未见变体由隔离的本地夹具提供，独立于训练样本并经 Oracle 校验。

| 验证项目 | 实测与证据 |
| --- | --- |
| 回归与新增重放 | 每族 `1` 个历史样本和 `1` 个新增样本，历史回归 `1/1`、新增重放 `1/1`，均为 `100%`。见 [`gate3_report.json`][gate3] 的 `families.*.evolution` |
| 未见变体与能力差异 | 每族各有 `1` 个独立未见变体，泛化率 `100%`、过度特化率 `0%`。正常演化的能力 `added=[]`、`removed=[]`；只读边界保持。见 [`gate3_report.json`][gate3] 的 `generalization`、`capability_diff` |
| 拒绝、激活和隔离 | 两族均拒绝篡改、能力扩张和回归失败的记录。经夹具审批激活 v2 后，每族 `20` 次执行注入 `5` 次回退（`25%`），超过冻结阈值 `20%`，自动隔离。独立 CLI 与 MCP 观察到持久状态，后续执行回到 v1。见 [`gate3_report.json`][gate3] 的 `policy`、`families.*.quarantine` |
| 正式门禁 | **未正式通过**。`mechanism_passed=true`，`human_approval_attested=false`，`summary.json` 为 `gate3.status=failed`。演化证据的真人命名复核和签批仍待完成。见 [`evaluation_snapshot.json`][evaluation]、[`summary.json`][summary]、[`GATE3_PROTOCOL.md`][p3] |

### 6.5 七类失败案例索引

完整档案见 [`docs/EXPERIMENTS_AND_FAILURES.md` 的「失败案例档案」][failures]。下列序号与原档案一致。

| 序号与案例 | 现场结果及证据 |
| --- | --- |
| 1. MCP Schema 不兼容 | 早期真实烟测发现字段命名与对象 Schema 不兼容。`43775e0` 修正 `inputSchema`、`outputSchema` 和结构化内容。修复后真实 `initialize → tools/list → jit_execute` 闭环可复核，修复前原始日志未归档。见 [`server.rs`][mcpserver]、[`test_harness.py`][pyharness]、[真实 Cargo MCP 记录][cargomcp] |
| 2. 非交互 Codex 工具授权失败 | 早期交互授权阻塞无人值守运行。冻结配置隔离其他工具，仅为本地 tracejit 的三项恢复链工具配置显式授权，并保留只读 shell。初次失败诊断未归档。见 [`protocol_snapshot.json`][snapshot]、[`run_gate1.py`][run1]、[真实 CI MCP 记录][cimcp] |
| 3. Cargo 业务失败的宿主误判 | Baseline A `0/5`，System `5/5`。A 将缺失许可证写为 `null` 并误判 `lockfile_consistency`；两次还误判 `path_dependencies`。原生报告正确保留业务失败。见原始样本第 [16][sample16]、[38][sample38]、[62][sample62]、[88][sample88]、[104][sample104] 行及 [`oracle.py`][oracle] |
| 4. 无检查点恢复实验超时 | `cargo_late_deopt/recovery_no_checkpoint/warm` 的 rep `2` 达宿主 `300` 秒超时，墙钟 `300,031.268 ms`，中间已签发 ticket，最终无 Oracle 结果、用量缺失。仅凭 stderr 尾部无法确定原因。见 [第 110 行][timeout] |
| 5. 轻量 CI 与多轮恢复的负 Token 收益 | `ci_healthy` 耗时降 `28.2%`，Token 降幅 `-52.3%`；检查点恢复 Token 和耗时降幅均为 `-45.3%`。见 [`summary.json`][summary] 及 [实验报告][failures] |
| 6. 真实 shell 轨迹保守拒编 | 普通及失败的 shell 读取归类 `ProcessExec`，高风险形态归类 `FileWrite`，失败退出码为 `1`，高风险步骤保留。未分类任务族原始轨迹编译退出码为 `1`。见 [`gate2_report.json`][gate2]、[脱敏扫描产物](https://github.com/DicSeek/tracejit/tree/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate2_gate3/scan/) |
| 7. Guard 与演化故障注入 | 越界、符号链接、大文件、坏 TOML、坏参数、错会话、过期、依赖漂移、断连和重试均命中预期。Gate 3 错误记录、能力扩张、回归失败均拒绝激活，两族 v2 均按策略隔离。见 [`guard_report.json`][guard]、[`gate3_report.json`][gate3] |

### 6.6 Pivot 决策

[工程规格 §10.3 与 §12][spec] 要求用端到端快路径成本、检查点恢复收益或相对人工脚本的真实摊销优势验证项目假设。Pilot 中 Guard 在登记范围内保持正确，两个种子技能具备可审计的确定性执行与显式回退能力。小工作区的模型输入受 Codex 固定上下文开销约束，System 快路径的输入 Token 中位数为 `81,568`，端到端 Token 阈值未达；Pilot 未单独量化固定上下文的因果贡献。恢复路径增加宿主回合，检查点对照和全部 Deopt 对照均录得负收益。Gate 2 的本地启动优势限于测量设定，当前摊销证据尚无法支持扩大自动编译投入。见 [`summary.json`][summary] 与 [实验报告的成本及 Pivot 分析][failures]。

工程方向收缩为轻量 **Guarded Runtime**，保留两个已审计原生只读技能、Guard 及低价值场景的显式直接回退，保留协议与失败证据用于回归。停止把当前高上下文宿主上的多轮 MCP 检查点恢复作为通用加速路线，收缩半自动编译和演化至已审计模板的实验范围，暂缓写操作、多宿主及通用 Agent JIT。三道正式门禁的历史状态按归档保留。

## 7. 开源合规与第三方许可审计

根 [`Cargo.toml`][cargo] 声明 `GPL-3.0-only`，六个成员清单均继承 `license.workspace = true`。根 [`LICENSE`][license] 是 GNU GPL v3 正文，按 [`check_licenses.py`][licensecheck] 的空白规范化规则，其 SHA-256 与脚本固定的 GPL v3 摘要相符。审计清单日期 `2026-12-06`，范围为锁定 Cargo metadata 中的第三方 crate 版本，包含传递与目标特定依赖。逐包清单的名称与版本同 [`Cargo.lock`][lock] 的第三方包匹配，**275/275** 均有审计允许的许可路径。Python 基准脚本的 AST 检查未发现第三方导入。见 [`THIRD_PARTY_LICENSES.md`][thirdparty] 和 [`check_licenses.py`][licensecheck]。

| 声明的许可表达式 | Crate 版本数 |
| --- | ---: |
| `MIT OR Apache-2.0` | 176 |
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
| **合计（20 种声明表达式）** | **275** |

分类表使用 [`THIRD_PARTY_LICENSES.md` 的 Declared license distribution][thirdparty] 口径，保留表达式形式。审计要求所选路径的 `AND` 条款均可接受，允许从 `OR` 或旧式 `/` 表达式选择许可，`WITH` 与例外按组合检查。审计还对捆绑源码单独记录，`libsqlite3-sys 0.37.0` 声明为 `MIT`，启用 `bundled` 选项所编译的上游 SQLite 源码由上游投入公有领域。再分发时仍须遵守所选许可及适用通知义务。见 [第三方清单及特殊许可说明][thirdparty]。

## 8. 快速上手与复现

### 8.1 构建与本地检查

从仓库根目录运行。准备 Git、Rust `1.95` 或更新版本及其 `rustfmt`、`clippy` 组件，以及 Python `3.11+`。Python harness 默认查找 `target/release/tracejit.exe`（Windows）或 `target/release/tracejit`（Unix）。见 [`README.md`][readme]、[`research/benchmarks/README.md`][benchreadme] 和 [`harness_common.py`][harness]。

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
cargo build --release -p tracejit --features experimental --locked
python -B research/benchmarks/check_licenses.py
python -B -m unittest discover -s research/benchmarks -p "test_*.py" -v
```

Windows PowerShell 本地运行示例。`--%` 保留传给原生程序的 JSON 引号，`TRACEJIT_DATA_DIR` 为本次终端选用独立状态目录。

```powershell
$previousTracejitDataDir = $env:TRACEJIT_DATA_DIR
$env:TRACEJIT_DATA_DIR = Join-Path ([IO.Path]::GetTempPath()) ("tracejit-cli-" + [guid]::NewGuid().ToString("N"))
.\target\release\tracejit.exe inspect
.\target\release\tracejit.exe --% run --skill rust_workspace_preflight --workspace-root . --params "{\"require_lockfile\":true}"
.\target\release\tracejit.exe --% run --skill repo_ci_compliance --workspace-root . --params "{\"required_workflows\":[\"ci.yml\"],\"required_triggers\":[\"push\",\"pull_request\"],\"rules\":[{\"id\":\"test\",\"file\":\".github/workflows/ci.yml\",\"contains\":[\"cargo test\"]}]}"
$env:TRACEJIT_DATA_DIR = $previousTracejitDataDir
```

### 8.2 零网络演示及 Codex MCP 配置

依赖已缓存时可用 `cargo build --release -p tracejit --features experimental --locked --offline` 离线构建。构建后单命令演示使用临时 Git 夹具和本地 stdio 服务。输出包含业务通过及失败的 `fast_result`、Oracle 核验、ticket 结算与漂移判废、shell 拒编、模板审批、演化激活与隔离，来源标记为 `offline fixtures`。见 [`demo.py`][demo]。

```powershell
python -B research/benchmarks/demo.py
```

按 [`docs/codex-mcp.toml`][mcpconfig] 将下列配置合并到 Codex CLI 的 `.codex/config.toml`。示例使用已构建的 release 二进制；数据目录请替换为本机当前用户有权限访问的绝对路径。每个 Codex 会话启动新的 MCP 服务进程，CLI 与 MCP 要共享激活和健康状态时配置相同数据目录。

```toml
[mcp_servers.tracejit]
command = 'D:\codex\tracejit\target\release\tracejit.exe'
args = ['--data-dir', 'C:\Users\YourName\AppData\Local\tracejit', 'serve']
```

### 8.3 归档重算与许可审计

下面复核 Guard、归档成本结果和完整许可 JSON。Guard 的符号链接用例需要本机创建符号链接的权限。历史重算读取 `research-pilot-2026-12` 独立工作副本中的归档，结果写到新的临时目录。许可检查调用 `cargo metadata --format-version 1 --all-features --locked`，`CARGO_NET_OFFLINE=true` 时要求依赖已缓存。见 [`run_guard_suite.py`][guardscript]、[`compute_cost_model.py`][cost]、[`check_licenses.py`][licensecheck]。

```powershell
$offline = Join-Path ([IO.Path]::GetTempPath()) ("tracejit-offline-" + [guid]::NewGuid().ToString("N"))
$archive = "<pilot-tag-checkout>/benchmarks/results/pilot-2026-12-06"
python -B research/benchmarks/run_guard_suite.py --output-dir (Join-Path $offline "guard")
python -B research/benchmarks/compute_cost_model.py --input-dir $archive --output-dir (Join-Path $offline "summary") --n 20
python -B research/benchmarks/check_licenses.py --json
```

### 8.4 真实 Gate 实验复跑

复跑归档 Pilot 时，在冻结提交 `43775e0` 的独立工作副本构建锁定二进制，按 [`protocol_snapshot.json`][snapshot] 和 [Gate 2/3 快照][gate23snapshot] 固定 CLI、provider、model、reasoning effort 与工具集合。真实采集会访问配置的 Codex provider 并使用模型配额。采集和汇总输出写到工作副本外。Gate 1 若遇到样本失败可返回 `1`，同时保留失败行，后续汇总须纳入这些行。见 [`research/benchmarks/README.md`][benchreadme]、[`run_gate1.py`][run1] 和 [`run_gate2_gate3.py`][run23]。

```powershell
cargo build --release -p tracejit --locked
$run = Join-Path ([IO.Path]::GetTempPath()) ("tracejit-pilot-" + [guid]::NewGuid().ToString("N"))
$gate1 = Join-Path $run "gate1"
$gate23 = Join-Path $run "gate2_gate3"
python -B research/benchmarks/run_gate1.py --cold 2 --warm 3 --concurrency 5 --output-dir $gate1
python -B research/benchmarks/run_guard_suite.py --output-dir $gate1
python -B research/benchmarks/run_gate2_gate3.py --output-dir $gate23
Copy-Item -LiteralPath (Join-Path $gate23 "gate2_report.json"), (Join-Path $gate23 "gate3_report.json") -Destination $gate1
python -B research/benchmarks/compute_cost_model.py --input-dir $gate1 --output-dir $gate1 --n 20
```

## 9. 已知局限与后续可选动作

当前科学结论受 Pilot 重复次数、恢复对照用量缺失、Gate 2 脚本标签和本地 CLI 配对测量、Gate 3 离线未见变体规模及真人签批缺口限制。运行时受 Cargo 子集、已审计只读模板、局部指纹覆盖和 TOCTOU 约束。公开归档保留实验与审计证据，精确回放需要新采集目录及其中记录的原始绝对夹具路径。见 [实验报告][failures]、[`SECURITY.md`][security] 和 [`CARGO_SUPPORT.md`][support]。

### 9.1 推送 GitHub、验证远端 CI、按需打 `v0.1.0` 标签

维护者先审阅本交付书和本地三笔提交，决定是否另行纳入交付书，并选定发布提交。交付时 `git remote -v` 无配置、`git tag --list v0.1.0` 无结果。若将 GitHub 仓库配置为 `origin`，可运行以下命令推送 `main`。随后在 GitHub Actions 核对 `tracejit-ci` 的 Windows、Ubuntu 检查均成功，且对应批准的提交 SHA。

```powershell
git remote -v
$remoteUrl = Read-Host "GitHub repository URL for origin"
git remote add origin $remoteUrl
git push -u origin main
```

已有正确 `origin` 时直接推送。维护者确认发布提交与 CI 记录后，按需执行下列标签命令。当前交付件仍是本地候选状态。

```powershell
$releaseCommit = Read-Host "Approved release commit SHA"
git tag -a v0.1.0 $releaseCommit -m "tracejit v0.1.0"
git push origin refs/tags/v0.1.0
```

### 9.2 采集 Gate 1 正式规模及完成 Gate 2/3 真人签批

另建输出目录，按 [正式协议][p1] 冻结条件和预注册指标，将第 8.4 节采集命令的 `--cold 2 --warm 3` 改为 `--cold 5 --warm 15`，每个适用组完成至少 `N=20`，保留失败及用量缺失行，重跑 Guard 并汇总。`compute_cost_model.py --n 20` 只设置摊销期，正式样本规模由实际采集的冷暖计数判定。

保留第 8.4 节新采集生成的 `$gate23` 及其原始工作区夹具。由真人按 [Gate 2 协议][p2] 逐轨迹复核可删除步骤、严重级与理由，签认复核后的 `labels.json`；按 [Gate 3 协议][p3] 查验候选/演化记录、回归、未见变体和能力差异，签批并归档审阅者身份、理由及对应记录。用真实审阅者信息重评，检查新报告及签批证据后再判定正式门禁。脚本用 `--reviewer` 和 `--review-rationale` 记录命名声明，签批证据由审阅者另行留档。见 [`run_gate2_gate3.py`][run23] 和 [`compute_cost_model.py`][cost]。

```powershell
$labels = Read-Host "Absolute path to human-reviewed labels.json"
$reviewer = Read-Host "Human reviewer name"
$rationale = Read-Host "Signed review rationale"
python -B research/benchmarks/run_gate2_gate3.py --output-dir $gate23 --evaluate-existing --labels $labels --reviewer $reviewer --review-rationale $rationale
$reviewed = Join-Path $gate23 "reviewed-evaluation"
Copy-Item -LiteralPath (Join-Path $reviewed "gate2_report.json"), (Join-Path $reviewed "gate3_report.json") -Destination $gate1
python -B research/benchmarks/compute_cost_model.py --input-dir $gate1 --output-dir $gate1 --n 20
```

### 9.3 按 Pivot 收缩为轻量 Guarded Runtime

1. 将产品路径收敛到两个原生只读技能、确定性报告和 Guard 失败后的显式直接回退，以 CLI 或单次 `jit_execute` 为主要入口。
2. 保留多轮检查点、审批演化机制和失败证据用于兼容、回归与有对照的实验。把通用恢复加速、任意轨迹编译、写操作与多宿主留在当前发布范围之外。
3. 为后续衡量预先冻结高频只读工作负载和对照，分别记录正确性、Token、端到端耗时、Deopt 比例与实测人工工时，用 [工程规格 §10.3、§12][spec] 的指标重新审视投入。

## 10. 项目交付核对签收单

| 核对项 | 文档证据位置 | 当前记录 | 签收确认 |
| --- | --- | --- | --- |
| 候选版本、许可、日期及三笔 Git 提交基线 | §1、§7 | 基线可复核 | ☐ |
| 工程规格 §11 六项发布前硬标准 | §2 | 工程交付达标 | ☐ |
| 两个只读技能、架构、支持边界与生命周期 | §3、§4 | 资产与边界已列明 | ☐ |
| Rust/Python 测试分布、CI 与本地复现 | §5、§8 | 源码计数与复现入口已核对 | ☐ |
| Gate 1 原始样本、Guard、恢复对照和摊销 | §6.1–§6.2 | `pilot_insufficient_n`，Guard 子项达标 | ☐ |
| Gate 2/3 真实语料、模板与演化验证 | §6.3–§6.4 | 机制有实证，正式状态均为 `failed`，真人签批待办 | ☐ |
| 七类失败案例与 Pivot 边界 | §6.5–§6.6 | 失败记录及数据差异已披露 | ☐ |
| 275 个第三方版本与许可分类 | §7 | 锁定清单与兼容路径已核对 | ☐ |
| 零网络演示、后续复跑及可选发布操作 | §8、§9 | 复现命令已列明，远端 CI 与标签由维护者决定 | ☐ |

| 签收角色 | 姓名或签名 | 日期 | 备注 |
| --- | --- | --- | --- |
| 交付方 |  |  |  |
| 工程验收方 |  |  |  |
| 项目维护者 |  |  |  |

[readme]: ../README.md
[cargo]: ../Cargo.toml
[lock]: ../Cargo.lock
[license]: ../LICENSE
[spec]: ../tracejit-final-engineering-spec.md
[architecture]: ARCHITECTURE.md
[security]: SECURITY.md
[support]: CARGO_SUPPORT.md
[failures]: EXPERIMENTS_AND_FAILURES.md
[thirdparty]: THIRD_PARTY_LICENSES.md
[mcpconfig]: https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/docs/codex-mcp.toml
[ci]: ../.github/workflows/ci.yml
[benchreadme]: ../research/benchmarks/README.md
[p1]: ../research/benchmarks/PROTOCOL.md
[p2]: ../research/benchmarks/GATE2_PROTOCOL.md
[p3]: ../research/benchmarks/GATE3_PROTOCOL.md
[schema]: ../research/benchmarks/schema.json
[cases]: ../research/benchmarks/case_builders.py
[oracle]: ../research/benchmarks/oracle.py
[baselineb]: ../research/benchmarks/baseline_b.py
[run1]: ../research/benchmarks/run_gate1.py
[run23]: ../research/benchmarks/run_gate2_gate3.py
[guardscript]: ../research/benchmarks/run_guard_suite.py
[proxy]: ../research/benchmarks/mcp_timing_proxy.py
[cost]: ../research/benchmarks/compute_cost_model.py
[harness]: ../research/benchmarks/harness_common.py
[demo]: ../research/benchmarks/demo.py
[licensecheck]: ../research/benchmarks/check_licenses.py
[pyoracle]: ../research/benchmarks/test_oracle.py
[pyharness]: ../research/benchmarks/test_harness.py
[pylicenses]: ../research/benchmarks/test_check_licenses.py
[privatefs]: ../crates/tracejit-core/src/private_fs.rs
[vmtests]: ../crates/tracejit-vm/tests/skills.rs
[recovery]: ../crates/tracejit-mcp/tests/recovery.rs
[mcplife]: ../crates/tracejit-mcp/tests/lifecycle.rs
[mcpsecurity]: ../crates/tracejit-mcp/src/security.rs
[mcpserver]: ../crates/tracejit-mcp/src/server.rs
[ingesttests]: ../crates/tracejit-ingest/tests/ingest.rs
[vault]: ../crates/tracejit-ingest/src/vault.rs
[compilertests]: ../crates/tracejit-compiler/tests/compiler.rs
[evolutiontests]: ../crates/tracejit-compiler/tests/evolution.rs
[clivault]: ../bins/tracejit/tests/cli_vault.rs
[clilife]: ../bins/tracejit/tests/cli_lifecycle.rs
[snapshot]: https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/protocol_snapshot.json
[summary]: https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/summary.json
[summarymd]: https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/summary.md
[samples]: https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/samples.jsonl
[guard]: https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/guard_report.json
[gate2]: https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate2_report.json
[gate3]: https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate3_report.json
[gate23snapshot]: https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate2_gate3/gate2_gate3_protocol.json
[captures]: https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate2_gate3/capture_manifest.json
[capturedir]: https://github.com/DicSeek/tracejit/tree/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate2_gate3/captures/
[labels]: https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate2_gate3/labels.json
[evaluation]: https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate2_gate3/evaluation_snapshot.json
[cargomcp]: https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate2_gate3/captures/cargo_healthy/mcp.jsonl
[cimcp]: https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate2_gate3/captures/ci_healthy/mcp.jsonl
[sample16]: https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/samples.jsonl#L16
[sample38]: https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/samples.jsonl#L38
[sample62]: https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/samples.jsonl#L62
[sample88]: https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/samples.jsonl#L88
[sample104]: https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/samples.jsonl#L104
[timeout]: https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/samples.jsonl#L110
