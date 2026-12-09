# P2 实验归档与失败案例

## 冻结环境与 Pilot 口径

2026-12-06 Pilot 使用 commit `43775e096149df57309db6fff04a0aeda3fa5c36`（`43775e0`），
`codex-cli 0.173.0`，provider / model / reasoning effort 为
`magpie / xingchiapi/gpt-6.1-sol / xhigh`。环境为
`Windows-11-10.0.22631-SP0`，CPU 标识 `AMD64 Family 25 Model 97 Stepping 2, AuthenticAMD`，
32 个逻辑 CPU，Python `3.13.0`，Rust `1.100.0`。冻结快照保存了提示词、工具配置和脚本摘要。
网络范围为配置的 Codex provider。Cold 使用全新 Git 夹具和隔离 Store，warm 在计时前预读文件并为 MCP arm 预热 Store。两者均启动新 Codex 会话，provider 缓存状态由返回的 cached input tokens 记录。
[Gate 1 快照](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/protocol_snapshot.json) ·
[Gate 2/3 快照](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate2_gate3/gate2_gate3_protocol.json)

Gate 1 按随机种子 `19431` 和并发 `5` 采集，每个适用的用例 × arm 为
`N=5 = 2 cold + 3 warm`。七类用例各跑 Baseline A（原生 Codex）、Baseline B（人工等效 Python 脚本）和 System（Codex + tracejit）。仅 `cargo_late_deopt` 增设 `recovery_no_checkpoint`，保留相同入口 MCP，随后由宿主从头审计。110 个样本保留全部 6 个失败。正式协议要求每组至少 `N=20`（5 cold + 15 warm），故 Gate 1 为 `pilot_insufficient_n`。Gate 2 和 Gate 3 的正式结果均为 `failed`。Gate 2 的 `human_labels_reviewed=false`，两者的 `human_approval_attested=false`。`Offline benchmark fixture` 是测试审批流程所用的夹具身份。
[正式协议](../research/benchmarks/PROTOCOL.md) ·
[样本](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/samples.jsonl) ·
[门禁摘要](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/summary.json) ·
[审核快照](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate2_gate3/evaluation_snapshot.json)

## Gate 1 端到端结果与 Guard 质量

下表为全部 44 个分组的中位数，Oracle 列给出校验通过数/样本数。这次归档的每组 Oracle 通过率与任务成功率相同。端到端耗时含启动和宿主工作。Token 取 input + output，缓存输入及推理输出是其中的子集。VM 是独立 `tracejit run` 墙钟时间，含进程启动和 Store 初始化。MCP 为计时代理记录的常规往返，Recovery 单列 `resume` 和 `complete` 往返，不含宿主诊断。两项基线的 VM、MCP、Recovery 为未发生调用时的零值。各组 IQR 和最小–最大值见归档。
[分布摘要](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/summary.md#gate-1-distributions) ·
[计时代理](../research/benchmarks/mcp_timing_proxy.py)

| 用例 | Arm | Cache | Oracle | Token | 端到端 ms | VM ms | MCP ms | Recovery ms |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `cargo_business_failure` | `baseline_a` | cold | 0/2 | 83,578.5 | 79,738.053 | 0.000 | 0.000 | 0.000 |
| `cargo_business_failure` | `baseline_a` | warm | 0/3 | 118,525 | 112,367.023 | 0.000 | 0.000 | 0.000 |
| `cargo_business_failure` | `baseline_b` | cold | 2/2 | 0 | 176.400 | 0.000 | 0.000 | 0.000 |
| `cargo_business_failure` | `baseline_b` | warm | 3/3 | 0 | 151.012 | 0.000 | 0.000 | 0.000 |
| `cargo_business_failure` | `system` | cold | 2/2 | 82,564.5 | 104,648.391 | 100.259 | 138.221 | 0.000 |
| `cargo_business_failure` | `system` | warm | 3/3 | 82,443 | 65,756.886 | 73.464 | 37.414 | 0.000 |
| `cargo_healthy` | `baseline_a` | cold | 2/2 | 96,906 | 80,197.101 | 0.000 | 0.000 | 0.000 |
| `cargo_healthy` | `baseline_a` | warm | 3/3 | 82,661 | 81,684.703 | 0.000 | 0.000 | 0.000 |
| `cargo_healthy` | `baseline_b` | cold | 2/2 | 0 | 158.396 | 0.000 | 0.000 | 0.000 |
| `cargo_healthy` | `baseline_b` | warm | 3/3 | 0 | 170.988 | 0.000 | 0.000 | 0.000 |
| `cargo_healthy` | `system` | cold | 2/2 | 82,547 | 82,446.871 | 106.969 | 106.387 | 0.000 |
| `cargo_healthy` | `system` | warm | 3/3 | 82,614 | 66,402.078 | 120.657 | 32.469 | 0.000 |
| `cargo_late_deopt` | `baseline_a` | cold | 2/2 | 54,698 | 61,887.889 | 0.000 | 0.000 | 0.000 |
| `cargo_late_deopt` | `baseline_a` | warm | 3/3 | 113,157 | 229,072.960 | 0.000 | 0.000 | 0.000 |
| `cargo_late_deopt` | `baseline_b` | cold | 2/2 | 0 | 164.509 | 0.000 | 0.000 | 0.000 |
| `cargo_late_deopt` | `baseline_b` | warm | 3/3 | 0 | 176.850 | 0.000 | 0.000 | 0.000 |
| `cargo_late_deopt` | `recovery_no_checkpoint` | cold | 2/2 | 199,414 | 120,089.921 | 84.633 | 125.782 | 0.000 |
| `cargo_late_deopt` | `recovery_no_checkpoint` | warm | 2/3 | 46,724 | 122,983.617 | 122.073 | 36.578 | 0.000 |
| `cargo_late_deopt` | `system` | cold | 2/2 | 265,723.5 | 203,001.075 | 111.761 | 108.587 | 27.777 |
| `cargo_late_deopt` | `system` | warm | 3/3 | 201,896 | 105,158.236 | 88.168 | 43.945 | 29.682 |
| `ci_healthy` | `baseline_a` | cold | 2/2 | 53,547 | 49,943.505 | 0.000 | 0.000 | 0.000 |
| `ci_healthy` | `baseline_a` | warm | 3/3 | 53,850 | 88,600.967 | 0.000 | 0.000 | 0.000 |
| `ci_healthy` | `baseline_b` | cold | 2/2 | 0 | 102.110 | 0.000 | 0.000 | 0.000 |
| `ci_healthy` | `baseline_b` | warm | 3/3 | 0 | 131.436 | 0.000 | 0.000 | 0.000 |
| `ci_healthy` | `system` | cold | 2/2 | 95,647.5 | 100,153.073 | 104.860 | 76.614 | 0.000 |
| `ci_healthy` | `system` | warm | 3/3 | 81,979 | 54,489.558 | 109.524 | 26.259 | 0.000 |
| `ci_invalid_yaml` | `baseline_a` | cold | 2/2 | 53,511 | 37,063.879 | 0.000 | 0.000 | 0.000 |
| `ci_invalid_yaml` | `baseline_a` | warm | 3/3 | 53,573 | 44,920.209 | 0.000 | 0.000 | 0.000 |
| `ci_invalid_yaml` | `baseline_b` | cold | 2/2 | 0 | 106.542 | 0.000 | 0.000 | 0.000 |
| `ci_invalid_yaml` | `baseline_b` | warm | 3/3 | 0 | 118.536 | 0.000 | 0.000 | 0.000 |
| `ci_invalid_yaml` | `system` | cold | 2/2 | 109,325.5 | 97,285.435 | 87.918 | 77.731 | 0.000 |
| `ci_invalid_yaml` | `system` | warm | 3/3 | 109,245 | 65,148.682 | 90.956 | 28.532 | 0.000 |
| `ci_missing_trigger` | `baseline_a` | cold | 2/2 | 80,748 | 55,973.232 | 0.000 | 0.000 | 0.000 |
| `ci_missing_trigger` | `baseline_a` | warm | 3/3 | 53,466 | 45,082.015 | 0.000 | 0.000 | 0.000 |
| `ci_missing_trigger` | `baseline_b` | cold | 2/2 | 0 | 129.162 | 0.000 | 0.000 | 0.000 |
| `ci_missing_trigger` | `baseline_b` | warm | 3/3 | 0 | 103.363 | 0.000 | 0.000 | 0.000 |
| `ci_missing_trigger` | `system` | cold | 2/2 | 82,021 | 69,412.397 | 111.357 | 82.811 | 0.000 |
| `ci_missing_trigger` | `system` | warm | 3/3 | 82,095 | 56,953.582 | 104.133 | 22.694 | 0.000 |
| `ci_missing_workflow` | `baseline_a` | cold | 2/2 | 80,842 | 56,507.137 | 0.000 | 0.000 | 0.000 |
| `ci_missing_workflow` | `baseline_a` | warm | 3/3 | 109,977 | 69,466.162 | 0.000 | 0.000 | 0.000 |
| `ci_missing_workflow` | `baseline_b` | cold | 2/2 | 0 | 119.335 | 0.000 | 0.000 | 0.000 |
| `ci_missing_workflow` | `baseline_b` | warm | 3/3 | 0 | 104.730 | 0.000 | 0.000 | 0.000 |
| `ci_missing_workflow` | `system` | cold | 2/2 | 82,021.5 | 56,977.092 | 89.376 | 77.444 | 0.000 |
| `ci_missing_workflow` | `system` | warm | 3/3 | 82,060 | 48,876.807 | 106.921 | 25.099 | 0.000 |

跨 cold/warm 合并样本取中位数，相对降幅按 `(基线 − System) / 基线` 计算。负值表示 System 成本上升。
表中的两条单独 Deopt 对 Baseline A 比较从原始行按同一公式计算，门禁的总体 Deopt 比较合并两类。
Baseline B 无模型调用，因此 Token 的相对降幅分母为零。
[原始样本](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/samples.jsonl) ·
[归档相对降幅](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/summary.md#gate-1-relative-reductions)

| System 用例或比较 | 基线 | Token 降幅 | 耗时降幅 |
| --- | --- | ---: | ---: |
| `cargo_healthy` | Baseline A | 0.1% | 18.7% |
| `cargo_business_failure` | Baseline A | 30.4% | 13.8% |
| `ci_healthy` | Baseline A | −52.3% | 28.2% |
| `ci_missing_workflow` | Baseline A | −1.3% | 20.4% |
| `ci_missing_trigger` | Baseline A | −1.7% | −13.3% |
| `cargo_late_deopt` | Baseline A | −143.7% | −87.2% |
| `ci_invalid_yaml` | Baseline A | −104.1% | −67.9% |
| `cargo_late_deopt` 检查点恢复 | `recovery_no_checkpoint` | −45.3% | −45.3% |
| 全部 Deopt（含 `ci_invalid_yaml` 直接回退） | Baseline A | −150.4% | −74.3% |

Oracle 汇总为 Baseline A `30/35`、Baseline B `35/35`、System `35/35`、
`recovery_no_checkpoint` `4/5`。快路径的预注册目标为 Token 至少降低 `50%`、耗时至少降低 `30%` 且成功率不低于 Baseline A。检查点恢复的 Token 目标为至少降低 `25%`。Pilot 中 `fast_threshold_met=false`、`recovery_threshold_met=false`。恢复对照含一条缺失用量的超时行，计入比较且 `all_usage_available=false`。
[门禁摘要](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/summary.json) ·
[正式协议](../research/benchmarks/PROTOCOL.md)

Guard 套件达到登记指标。12 个正常变体（6 Cargo、6 CI）均返回通过 Oracle 的 `fast_result`，误 Deopt `0/12`（`0%`）。5 个文件/参数故障和 6 个 ticket 生命周期故障都返回预期结果，共 11 项、0 静默错误，`complete_coverage=true`、`passed=true`。
[Guard 报告](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/guard_report.json)

## Gate 2 与 Gate 3 真实轨迹及机制验证

**Gate 2 切片。** 六份脱敏真实 Codex rollout 包含四份正常读、一次失败读和一次高风险 shell。冻结的脚本标签下，语料 TP / FP / FN 为 `4 / 0 / 4`，Precision `100%`，Recall `50%`，误删率 `0%`。高风险受保护步骤 `1` 个，静默误删 `0`。六份原始轨迹均被 `scan` 拒绝。对两个正向用例族的原始轨迹对和负例对，`compile` 均因 `codex.unclassified` 无审计模板拒绝。正式 Gate 2 仍为 `failed`，人工标签与审批均未见证。
[Gate 2 报告](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate2_report.json) ·
[语料清单](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate2_gate3/capture_manifest.json) ·
[冻结标签](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate2_gate3/labels.json)

**Gate 2 模板。** `rust_workspace_preflight` 和 `repo_ci_compliance` 各使用两份不同参数的真实 MCP 返回载荷做规范化输入。每族精确重放 `2/2`，登记反例全部符合预期，跨参数验证 `2/2` 族。编译实测分别为 `182.180 ms` 和 `78.506 ms`。四个配对仓库中，System 本地 CLI 审计相对 Baseline B 的启动加只读审计耗时中位配对变化为 `-46.0%`（原始配对降幅 `0.45954870123093533`），每仓库各测一次且结果均经验证。
[Gate 2 报告](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate2_report.json) ·
[Cargo 规范化样本](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate2_gate3/captures/cargo_healthy/normalized.json) ·
[CI 规范化样本](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate2_gate3/captures/ci_healthy/normalized.json)

**Gate 3 演化。** 两族分别从 v1 全量重编译 `1` 个历史和 `1` 个新增样本，历史回归率和新增重放率均为 `100%`。两族各用 `1` 个独立离线未见变体验证，泛化率 `100%`、过度特化率 `0%`。正常演化的能力增删为空。两个 v2 在实验 Store 中完成了夹具审批、激活及可持久化自动隔离。篡改记录、扩大能力和回归失败均拒绝激活。`mechanism_passed=true`，正式 Gate 3 因 `human_approval_attested=false` 仍为 `failed`。
[Gate 3 报告](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate3_report.json) ·
[Gate 3 协议](../research/benchmarks/GATE3_PROTOCOL.md)

## 摊销成本与 Pivot

`Total(N) = Compile + Review + TuneAndMaintain(N) + N × [(1 − Pdeopt) × Fast + Pdeopt × Deopt]`

成本使用时间等效毫秒，人工 1 分钟折算为 `60,000 ms`。归档的成本外推取 `N=20`，样本数口径仍为 `N=5`。
实验混合的 `Pdeopt=10/35≈0.286`，含签发 ticket 与直接回退。`Fast=57,741.088 ms`，
`Deopt=107,856.239 ms`，为对应类别的实测端到端中位数。Deopt 纳入观测到的重验、宿主恢复、额外调用和重试。混合后的单次执行估计为 `72,059.703 ms`。两族的编译耗时相加为 `260.687 ms`。人工是声明估计，System 审阅 `30` 分钟、初始调优 `15` 分钟、每百次维护 `10` 分钟；Baseline B 实现 `120` 分钟、审阅 `30` 分钟、每百次维护 `10` 分钟。
[成本输入与计算结果](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/summary.json)

| 路径 | `Total(20)`（时间等效 ms） | System 的持续盈亏平衡 |
| --- | ---: | --- |
| System | 4,261,454.738 | — |
| Baseline A | 1,407,853.962 | `no_sustained_break_even` |
| Baseline B | 9,122,628.718 | `no_sustained_break_even` |

在声明估计下，System 的模型成本仅在 `N≤87` 时低于或等于 Baseline B。较低的初始投入带来了这段优势，在该模型中，System 每次执行的边际成本更高。相对 Baseline A，System 无正整数 `N` 的盈亏平衡点。
[摊销汇总](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/summary.md#amortized-cost) ·
[成本模型](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/summary.json)

P2 按工程规格 §10.3 和 §12 收缩为 Guarded Runtime，保留两个高确定性、经审计的原生只读能力及 Guard 失败显式回退。小规模工作区的快路径 Token 收益尚未得到证实。当前高上下文 Codex 宿主上的多轮 MCP Deopt 检查点恢复在本次 Pilot 的 Token 与耗时上均为负净收益，保留其机制和失败证据，加速假设不作为发布结论。半自动编译和演化限定于已审计模板的实验机制，暂缓拓展自动编译范围、写操作和多宿主。
[工程规格 §10.3、§12](../tracejit-final-engineering-spec.md) ·
[Pilot 摘要](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/summary.md)

## 可复现演示

从仓库根目录运行。需要 Git、Python 3.11+ 和锁定的 release 二进制。依赖已缓存时可用
`cargo build --release -p tracejit --features experimental --locked --offline` 构建。单命令零网络演示使用临时本地夹具，覆盖业务成功与失败的 `fast_result`、Oracle 校验、ticket 恢复和漂移判废、shell 拒编、模板审批以及演化后的隔离。
[演示脚本](../research/benchmarks/demo.py)

```powershell
python -B research/benchmarks/demo.py
```

离线复现 Guard、归档成本汇总和许可检查。Guard 的符号链接用例需要本机创建符号链接的权限。成本汇总读取 `research-pilot-2026-12` 独立工作副本中的 JSON/JSONL，输出到新的临时目录。
[Guard 脚本](../research/benchmarks/run_guard_suite.py) ·
[成本脚本](../research/benchmarks/compute_cost_model.py) ·
[许可清单](THIRD_PARTY_LICENSES.md)

```powershell
$offline = Join-Path ([IO.Path]::GetTempPath()) ("tracejit-offline-" + [guid]::NewGuid().ToString("N"))
$archive = "<pilot-tag-checkout>/benchmarks/results/pilot-2026-12-06"
python -B research/benchmarks/run_guard_suite.py --output-dir $offline
python -B research/benchmarks/compute_cost_model.py --input-dir $archive --output-dir $offline --n 20
python -B research/benchmarks/check_licenses.py
```

完整 Gate 1–3 Pilot 的采集命令如下。在 `43775e0` 的工作副本构建锁定版本，使用冻结快照中的 CLI、provider、model 和 reasoning effort。真实 Codex 命令会访问配置的 provider 并消费模型用量。Gate 1 默认选择全部七类用例和适用的 arm。若有单次样本失败，Gate 1 runner 返回 `1` 并保留失败行，其余步骤继续使用已落盘结果。输出目录放在工作副本之外。
[运行说明](../research/benchmarks/README.md) ·
[冻结配置](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/protocol_snapshot.json)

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

按正式 Gate 1 规模采集时，将整段命令中的 `--cold 2 --warm 3` 改为 `--cold 5 --warm 15`，并使用新的输出目录。
正式 Gate 2/3 审核以新采集目录中已人工复核的标签、审阅者与审阅理由重新评估。回放依赖原始采集目录和规范化记录引用的绝对夹具路径，发布归档仅保留证据文件。下列命令在新采集结束并保留原夹具时执行，输出 `reviewed-evaluation/`，无需重新启动 Codex。
[Gate 2 协议](../research/benchmarks/GATE2_PROTOCOL.md) ·
[Gate 3 协议](../research/benchmarks/GATE3_PROTOCOL.md) ·
[归档运行参数](../research/benchmarks/run_gate2_gate3.py)

```powershell
$labels = Read-Host "Absolute path to human-reviewed labels.json"
$reviewer = Read-Host "Reviewer's name"
$rationale = Read-Host "Review rationale"
python -B research/benchmarks/run_gate2_gate3.py --output-dir $gate23 --evaluate-existing --labels $labels --reviewer $reviewer --review-rationale $rationale
$reviewed = Join-Path $gate23 "reviewed-evaluation"
Copy-Item -LiteralPath (Join-Path $reviewed "gate2_report.json"), (Join-Path $reviewed "gate3_report.json") -Destination $gate1
python -B research/benchmarks/compute_cost_model.py --input-dir $gate1 --output-dir $gate1 --n 20
```

## 失败案例档案（Failure Cases Dossier）

1. **真实 Codex 烟测发现 MCP Schema 不兼容。** MCP `2025-06-18` 的 `tools/list` 使用对象型 `inputSchema` 和可选的对象型 `outputSchema`。旧版序列化使用 `input_schema` / `output_schema`，`jit_execute.params` 用 `oneOf`，`jit_health` 则声明数组型输出并将数组放入 `structuredContent`。`43775e0` 修正字段名、声明显式对象型参数和适用的对象型输出，保留 VM 的逐技能校验。`jit_health` 的数组由文本内容返回。原始修复前烟测日志未随 Pilot 归档，修复本身可用 Git 历史和兼容测试复核。归档的修复后 MCP 记录显示 `initialize`、`tools/list` 和 `jit_execute` 成功闭环。
   [MCP 实现](../crates/tracejit-mcp/src/server.rs) ·
   [兼容回归测试](../research/benchmarks/test_harness.py) ·
   [真实 MCP 记录](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate2_gate3/captures/cargo_healthy/mcp.jsonl)
2. **非交互 `codex exec` 工具授权失败。** 早期烟测的默认授权要求交互确认，无人值守流程无法完成确认。冻结方案用会话级覆盖禁用其他已配置 MCP server、插件和 web search，保持 `approval_policy="never"`、只读 shell，仅对本地 tracejit 的 `jit_execute`、`jit_resume_deopt`、`jit_complete_deopt` 显式配置 `approval_mode="approve"`。每个样本使用隔离 `--data-dir` 和计时代理。初次授权失败的诊断未随 Pilot 归档，冻结快照与真实 MCP 记录给出隔离配置和上线前的调用证据。
   [工具配置快照](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/protocol_snapshot.json) ·
   [隔离配置实现](../research/benchmarks/run_gate1.py) ·
   [真实 MCP 记录](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate2_gate3/captures/ci_healthy/mcp.jsonl)
3. **`cargo_business_failure` 中 Baseline A 为 `0/5`，System 为 `5/5`。** 五次 Baseline A 均以 `host_completed` 结束，却将 `crates/omega` 的缺失许可证表示为 `null`，Oracle 的规范值是空字符串。五次还把 `lockfile_consistency` 判为 `fail`，真实期望为 `pass`，因为缺失锁文件由 `lockfile_present` 单独报告。Cold rep 0 和 warm rep 2 也将 `path_dependencies` 误判为 `fail`。System 的五次 `fast_result` 均经 Oracle 校验，正确报告了业务失败。
   [冷样本一](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/samples.jsonl#L16) ·
   [冷样本二](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/samples.jsonl#L38) ·
   [暖样本一](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/samples.jsonl#L62) ·
   [暖样本二](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/samples.jsonl#L88) ·
   [暖样本三](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/samples.jsonl#L104) ·
   [Oracle](../research/benchmarks/oracle.py)
4. **`cargo_late_deopt` 的 `recovery_no_checkpoint` warm rep 2 超时。** 归档错误为 `codex timed out after 300 seconds`，墙钟 `300,031.268 ms`。MCP 已返回 `deopt_issued`，该样本未取得 Oracle 校验结果，`success=false`、`oracle_validated=false`、`usage_available=false`。`tokens=0` 是用量缺失时的记录值。stderr 尾部显示 `Reading additional input from stdin...`，仅凭此行无法确定超时原因。该行计入 warm `2/3` 与全组 `4/5` 成功率。
   [超时样本](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/samples.jsonl#L110) ·
   [用量提取与超时处理](../research/benchmarks/run_gate1.py)
5. **轻量 CI 与检查点恢复的负 Token ROI。** 在同一高上下文宿主上，`ci_healthy` System 耗时中位数下降 `28.2%`，Token 从 Baseline A 的 `53,819` 增至 `81,979`（降幅 `−52.3%`）。`ci_missing_workflow` 与 `ci_missing_trigger` 的 Token 降幅也为负。`cargo_late_deopt` 的多轮 MCP 恢复需要 `execute → resume → 宿主只读审计 → complete`，与无检查点相比，归档中位数 Token 从 `139,501` 增至 `202,652`，耗时从 `122,983.617 ms` 增至 `178,657.020 ms`。两个降幅均为 `−45.3%`，包含缺失用量的超时行，因果归因受小样本和用量缺失限制。
   [端到端比较与样本分布](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/summary.md) ·
   [恢复指令](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/protocol_snapshot.json)
6. **真实 Codex shell 轨迹保守拒编。** 四份正向轨迹中的 Git 状态读取和 `failed_shell_read` 的失败命令均被标记为 `ProcessExec`。`high_risk_shell` 的提交形态命令退出码为 `1`，保守标记 `FileWrite`，高风险步骤保留。原始任务族 `codex.unclassified` 无已审计模板，`compile` 返回 `1`。规范化编译使用捕获的结构化 MCP 结果。
   [正向扫描](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate2_gate3/scan/ci_healthy.json) ·
   [失败读取扫描](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate2_gate3/scan/failed_shell_read.json) ·
   [高风险扫描](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate2_gate3/scan/high_risk_shell.json) ·
   [Gate 2 编译和退出码](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate2_report.json)
7. **Guard 和演化故障注入。** Gate 1 中路径越界返回 `fallback_required`，符号链接逃逸和超 4 MiB 文件均返回 `execution_error`。坏 TOML 返回 `fallback_required`，非法参数返回 `invalid_params`。错会话 ticket 返回 `wrong_session`，过期返回 `ticket_expired`，resume 前或 complete 前发生依赖漂移均返回 `invalidated`。断连后重连签发新 ticket，幂等重试返回 `recovery_closed`。Gate 3 中两族都拒绝了篡改 `historical_regression_rate` 的记录、增加 `process_exec` 的能力扩张、以及将新样本输出 `schema_version` 改为 `0` 的重放回归故障（新样本通过率 `0/1`）。两族 v2 正常激活后，在 `20` 次运行中注入 `5` 次回退，Deopt 率 `25%` 超过冻结阈值 `20%`，触发自动 `quarantined`。独立 CLI 和 MCP 进程读到同一持久化状态，后续执行落回 v1。
   [Gate 1 故障记录](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/guard_report.json) ·
   [Gate 3 拒绝与隔离记录](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate3_report.json) ·
   [篡改样本](https://github.com/DicSeek/tracejit/blob/research-pilot-2026-12/benchmarks/results/pilot-2026-12-06/gate2_gate3/rust_workspace_preflight/tampered.json)
