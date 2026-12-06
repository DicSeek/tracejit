# `tracejit`：Agent 轨迹编译与受控降级运行时

> **文档版本**：Final 1.0  
> **主力语言**：Rust（Edition 2024）  
> **开源协议**：GNU GPLv3（SPDX：`GPL-3.0-only`）  
> **首期宿主**：Codex CLI  
> **项目目标**：把高频、可复用的 Agent 确定性工具轨迹编译为本地 Guarded Skill；正常时减少 Agent 工具循环，不适用或环境漂移时安全降级，并量化证明其端到端收益。

## 0. 项目摘要

Coding Agent 经常反复执行结构相同的只读任务，例如发版体检、CI 配置检查和仓库结构审计。每次都重新经历多轮模型推理与工具调用，带来可避免的延迟与 Token 开销。

`tracejit` 将这类任务表示为带能力约束、输入输出 Schema、环境依赖和 Guard 的 `SkillIR`，由本地 Rust VM 执行。项目分三步验证：

1. **Gate 1**：用手工种子 IR 验证本地运行时、Guard 和逻辑检查点恢复是否有真实收益。
2. **Gate 2**：用真实 Codex 轨迹验证保守切片与半自动编译是否优于直接使用 Agent 或人工脚本。
3. **Gate 3**：验证全量重编译、回归与泛化门禁是否足以支撑技能演化。

本项目的工程本质是 **Trace Mining + Guarded Workflow Compiler**。`JIT` 描述热点识别、快路径执行和失效降级的分层思想，不暗示机器码编译。首期不追求通用 Agent 自动化，只验证一个可证伪的窄命题：

> 对高频、确定性、只读任务，受控本地快路径能否在保持正确性的同时降低端到端成本；环境变化时，逻辑检查点能否在特定场景下进一步降低恢复成本。

## 1. 范围与非目标

### 1.1 首期边界

| 维度 | Gate 1（v0.1） | 后续阶段 |
| --- | --- | --- |
| 任务属性 | 只读、确定性、幂等 | `ReversibleWrite` 需独立事务与补偿设计 |
| 技能来源 | 两个经过人工审计的种子 `SkillIR` | Gate 2 才引入轨迹采集与半自动编译 |
| 执行算子 | Stage 1A 仅 Rust 原生只读算子 | Stage 1B 按需增加受限只读进程 |
| 宿主 | Codex CLI | 其他宿主与通用 MCP Proxy 移至 v0.4+ |
| 模型调用 | 快路径内无 `SemanticHole` | 远期单独评估强类型语义槽位 |
| 技能演化 | 无自动重编译 | Gate 3 采用全量重编译，不保留局部热补丁假设 |

### 1.2 明确非目标

- 不把任意 Agent 会话自动转换成可靠程序。
- 不对操作系统进程、文件系统或外部服务做透明快照。
- 不保证 Guard 能发现所有错误，不宣称零误报或零漏报。
- 不为宿主在 Deopt 后生成的结论提供自动正确性证明。
- 不把只读能力声明当作完整的操作系统级安全沙箱。
- 不以“本地 VM 毫秒级”替代端到端用户体验指标。

## 2. 核心概念与技术问题

### 2.1 核心概念

- **Fast Path**：技能适用且 Guard 全部通过时，由本地 VM 直接返回经 Schema 校验的结构化结果。
- **Applicability Guard**：判断当前输入是否仍在技能声明支持的语义范围内。
- **Execution Guard**：判断工具、解析器或 VM 是否正确完成当前步骤。
- **Outcome Check**：表达被检查对象是否符合业务规范；失败是有效检查结果，不是技能失败。
- **Deopt**：技能遇到不支持的结构、失效假设或执行错误时停止快路径，不静默生成貌似正常的结果。
- **Logical Checkpoint**：保存已完成只读步骤的最小数据流结果及其依赖指纹，不是 OS 快照。
- **Recovery Contract**：宿主与运行时之间的协作协议，约束检查点使用、环境重验、完成结算与超时处理。

### 2.2 三个核心技术问题

1. **数据依赖恢复**：区分日志可证明的引用、启发式推测和未知依赖，避免把有隐式作用的步骤误删为“噪音”。
2. **Guard 合成与校准**：在适用性、执行正确性和业务结果之间建立清晰边界，并量化误报、漏报和恢复开销。
3. **逻辑检查点恢复**：只复用已记录且经重验仍有效的只读结果，明确 TOCTOU、宿主违规与结果可信度的边界。

## 3. 种子技能与端到端案例

### 3.1 Stage 1A：`rust_workspace_preflight`

技能输出一份发版体检报告，至少包含：

- Git HEAD 与工作区状态；
- Workspace 结构及各成员清单；
- 成员版本与许可证的一致性结果；
- 外部 path/git 依赖检查结果；
- 每一项检查的证据、状态和诊断信息。

原生只读步骤：

1. `git_state`：读取 HEAD 和工作区状态；非 Git 工作区返回明确状态。
2. `root_manifest`：读取并解析根 `Cargo.toml`。
3. `member_manifests`：根据 Workspace 配置解析成员清单。
4. `lock_audit`：结合 manifests 与 `Cargo.lock` 分析依赖来源。
5. `assemble_report`：汇总为符合输出 Schema 的 JSON。

必须区分以下情况：

| 情况 | 分类 | 行为 |
| --- | --- | --- |
| 成员缺少版本、许可证不一致 | `OutcomeCheck` 不通过 | 正常返回“不适合发布”的报告，不 Deopt |
| `Cargo.lock` 缺失 | 按技能规则形成检查结果 | 若要求锁文件则报告失败；不冒充环境漂移 |
| 根目录不是受支持的 Workspace | `ApplicabilityGuard` 失败 | 根据检查点价值选择直接降级或签发 ticket |
| TOML 解析失败 | 输入结构或执行错误 | 返回明确诊断，不生成正常报告 |
| VM 内部错误 | `ExecutionGuard`/运行时错误 | 终止执行并记录故障，不伪称任务不适用 |

### 3.2 Cargo 语义支持契约

实现与测试必须覆盖：

- `version.workspace = true`、`license.workspace = true` 等 Workspace 继承；
- `members`、`exclude` 和成员 glob；
- Workspace 成员与本地 path 包在 lockfile 中可能没有 `source`；
- 不能把所有非 `registry+` 来源条目一概判为外部依赖；
- lockfile 审计必须结合 manifests 与依赖声明，而非只看 `source` 字段。

首期可以明确不支持部分复杂 Cargo 特性，但必须在 Applicability Guard 中识别并安全降级，不能悄悄返回错误报告。

### 3.3 Stage 1B：`repo_ci_compliance`

增加第二个独立种子技能，检查仓库 CI 配置、必需工作流、触发条件和声明式规范。它用于验证 Gate 1 的结论不是某一个 Cargo 技能的特例；仅在确有需要时引入受限只读子进程。

### 3.4 两条快路径与降级路径

**快路径**：用户请求体检，Codex 调用一次 `jit_execute`；VM 返回结构化报告；Codex 生成最终答复。快路径没有中间 Agent 工具循环，但仍计入最初的工具选择和最终结果生成成本。

**低价值早期降级**：若根清单很快暴露出不支持的结构，已有检查点只有少量 Git 状态，则直接返回 `fallback_required`。宿主从头处理，避免为了使用 ticket 而额外增加 `resume` 和 `complete` 两次调用。

**中后段恢复示例**：VM 已读取根清单和多个成员清单，在依赖审计阶段遇到明确不支持的 Cargo 结构。此时已有检查点可能显著减少重复读取，运行时签发 ticket；宿主经重验后复用这些摘要，完成剩余任务并结算。

检查点是否值得签发由预定义策略决定，至少考虑已完成步骤数、检查点大小、剩余目标、预计重读成本和协议固定开销。该策略及其阈值必须纳入 Benchmark，不能只展示最有利案例。

## 4. IR、Guard 与能力模型

### 4.1 最小 `SkillIR`

```rust
pub struct SkillIr {
    pub id: String,
    pub version: u32,
    pub input_schema: serde_json::Value,
    pub output_schema: serde_json::Value,
    pub applicability: Vec<Guard>,
    pub steps: Vec<IrStep>,
    pub capabilities: CapabilityManifest,
    pub recovery_policy: RecoveryPolicy,
}

pub struct IrStep {
    pub id: String,
    pub op: StepOp,
    pub execution_guards: Vec<Guard>,
    pub outcome_checks: Vec<OutcomeCheck>,
    pub reads: ReadDeclaration,
}
```

`SkillIR` 必须可审计、可版本化，并记录支持范围、已知限制、权限、依赖读取集合和恢复策略。任何新算子都必须显式声明副作用与可恢复性。

### 4.2 结果状态

统一区分：

- `fast_result`：技能执行成功；其中业务检查可以通过或不通过。
- `fallback_required`：不适用或检查点不值得保存，宿主从头执行。
- `deopt_issued`：存在有价值检查点，等待恢复授权。
- `execution_error`：VM 或算子执行失败。
- `invalid_params` / `capability_denied`：请求不合法或权限不足。

这些状态必须分别计量，不能把所有非正常路径都算作 Deopt，也不能把业务检查失败算作 Guard 误报。

## 5. MCP 恢复协议

### 5.1 接口

- `jit_execute(skill_id, workspace_root, params)`：执行技能，返回快路径、直接降级、Deopt ticket 或执行错误。
- `jit_resume_deopt(ticket_id)`：验证作用域与环境，授权返回检查点和剩余目标。
- `jit_complete_deopt(ticket_id, outcome, result_summary)`：再次检查已记录依赖，结算恢复过程并记录遥测。

接口必须定义输入输出 Schema、错误码、超时、会话绑定和重试行为。`workspace_root` 在创建 ticket 时规范化为绝对路径，并绑定到当前 MCP 会话。

### 5.2 状态机

```text
DeoptIssued
  ├─ resume 成功 ───────────────> ResumeValidated
  │                                ├─ complete 成功 ───────> RecoveryClosed
  │                                ├─ complete 发现依赖漂移 ─> Invalidated
  │                                └─ TTL 到期 ────────────> Expired
  ├─ resume 发现依赖漂移 ────────> Invalidated
  └─ TTL 到期 ─────────────────> Expired
```

`RecoveryClosed` 仅表示：宿主报告已结束恢复，协议完成结算，且已记录依赖在结算校验时未发现变化。它不表示系统验证了宿主结论，也不表示整个工作区未被修改。

宿主结果可信度必须单独记录：

- `host_reported_completed`：宿主声明完成；
- `oracle_validated`：评测环境中的独立 Oracle 验证通过；
- `host_reported_failed` / `abandoned`：宿主失败或放弃。

生产遥测不得把 `RecoveryClosed` 自动计为任务成功。

### 5.3 重验与环境指纹

```rust
pub struct EnvFingerprint {
    pub git_head: Option<String>,
    pub worktree_digest: Option<String>,
    pub read_set: BTreeMap<String, String>,
    pub glob_digests: BTreeMap<String, String>,
}
```

- `git_head`：Git HEAD；非 Git 工作区为 `None`。
- `worktree_digest`：已跟踪文件变化的确定性摘要。
- `read_set`：前置步骤实际读取文件的相对路径与内容摘要。
- `glob_digests`：目录列举的匹配路径集合摘要。
- 未跟踪文件默认不影响无关恢复；一旦被读取或进入 glob，就必须纳入指纹。
- 非 Git 工作区完全依赖 `read_set` 与 `glob_digests`，因此只能提供有限的局部变化检测。

重验只能降低陈旧状态风险，不能消除校验与宿主后续工具调用之间的 TOCTOU 窗口。恢复期间禁止宿主修改工作区属于协作约束，而不是系统强制沙箱。

### 5.4 ticket 安全、重试与清理

- ticket 使用 128-bit CSPRNG 不透明令牌，绑定 `workspace_root`、`skill_id` 和 `mcp_session_id`。
- 状态迁移使用 SQLite 事务和 CAS，重复迁移不能重复改变状态。
- `resume` 首次成功后缓存响应；同一会话因超时重试时返回相同检查点，而不是报“已消费”。
- `complete` 对相同请求幂等返回已保存的结算结果；不同请求体复用同一 ticket 时拒绝。
- 日志只记录 ticket 短前缀，不记录检查点明文。
- 默认 TTL 为 15 分钟；到期后进入 `Expired` 并清理关联数据。
- ticket 泄露可能导致已脱敏工作区摘要泄露，因此不将其视为跨会话或跨用户的公开凭证。

## 6. 安全与隐私

### 6.1 文件与进程边界

- 文件访问通过 `cap-std` 的目录能力句柄实施，降低路径逃逸和符号链接遍历风险。
- `cap-std` 不自动约束 `gix`、子进程、SQLite 或网络访问；这些组件必须单独限制路径和权限。
- Stage 1A 不使用通用 `ShellExec`。
- 后续只读子进程必须禁止 shell 解释器，使用已验证的绝对可执行路径、完整参数模式、环境白名单、超时和输出上限。
- Windows Job Object、Linux `bwrap`/`seccomp` 只是进程隔离组件，不能自动使任意命令变为只读。

### 6.2 数据与密钥

- SQLite 和常规日志默认不保存原始文件内容、命令输出和工具响应明文。
- 默认保存带密钥 `HMAC-SHA256` 和最小脱敏预览；HMAC 用于降低低熵内容被字典验证的风险，不替代访问控制。
- 每安装实例的 HMAC 密钥由 CSPRNG 生成，使用当前用户 ACL 或操作系统安全存储保护，与数据文件分离；记录非敏感 `key_id`。
- 密钥轮换后旧摘要保持只读并标记 `key_id`；密钥丢失会使相关历史指纹不可比较，必须安全重建索引，不伪造匹配。
- Gate 2 的会话隔离模式使用仅驻内存的 DEK 和 AEAD 加密。显式启用 `scan --store` 时，使用受当前用户 ACL 或 Unix `0700`/`0600` 权限保护的安装级 keyring，通过独立的 HKDF 用途派生 AES-256-GCM 密钥。信封认证轨迹 ID、密钥 ID 和过期时间。轮换原子更新活动密钥并保留历史密钥。`traces` 按 ID 列出已认证且未过期的摘要，访问时尝试清理到期信封，并汇总报告跳过的坏信封。
- `zeroize` 与文件删除只是降低残留风险；文档不得承诺所有存储介质上的不可恢复擦除。
- Redactor 覆盖日志、文件预览、工具响应、检查点、回放夹具和审计表，其作用为降低泄露风险，而非绝对保证。

## 7. Gate 2：轨迹采集与半自动编译

### 7.1 数据依赖证据

```rust
pub enum DepEvidence {
    ObservedRef { source_seq: u32, field_path: Option<String> },
    InferredDep { source_seq: u32, confidence: f32, rationale: String },
    UnknownDep { reason: String },
}
```

Codex 日志通常无法证明模型内部引用了哪些字段，因此：

- 只有日志明确展示的参数传递或结构化引用可标记为 `ObservedRef`。
- 值匹配、HMAC 匹配和时间相关性只能标记为 `InferredDep`。
- 无法证明依赖或独立性的步骤标记为 `UnknownDep`，禁止自动删除。
- 自动切片只提出候选，不直接激活技能；任何切片都需回放、Guard 反例测试和人工确认。
- 对复杂轨迹，系统应优先拒绝编译，而不是通过大量人工猜测勉强生成技能。

### 7.2 编译门禁

候选技能必须同时满足：

1. 最终输出与关键分支的数据依赖闭合，或未知部分完整留在宿主侧。
2. 至少两条同类成功轨迹支持参数泛化，或人工明确声明参数契约。
3. 所有步骤属于只读能力集合。
4. 外部读取、解析和环境假设具有对应 Guard，并通过反例测试。
5. 新技能通过全部回放样本、Schema 校验、能力审计与人工审批。

“确定性步骤比例”不作为可编译性的替代指标。

## 8. Gate 3：技能演化

技能演化采用**全量重编译 + 全量验证**，不默认保留失败点之前的 IR：

- 新样本与全部历史回归样本均通过；
- 报告未见变体泛化率和过度特化情况；
- 输出能力清单 Diff，新增读取、进程或权限时重新审批；
- Deopt 率达到预设阈值时进入 `Quarantined`，停止自动暴露；
- 回归失败、依赖证据不足或 Guard 无法校准时拒绝发布新版本。

## 9. 工程结构

```text
tracejit/
├── Cargo.toml
├── LICENSE
├── crates/
│   ├── tracejit-core/       # SkillIR、Guard、协议类型、指纹与结果状态
│   ├── tracejit-vm/         # 只读 VM、Guard、Outcome Check、环境指纹
│   ├── tracejit-mcp/        # 三个 MCP 方法、ticket 状态机与 SQLite
│   ├── tracejit-ingest/     # Gate 2：Codex 轨迹、依赖证据与安全存储
│   └── tracejit-compiler/   # Gate 2/3：切片、参数提升、Guard 与重编译
├── bins/tracejit/           # run / serve / inspect / approve / scan / compile
└── benchmarks/              # 固定实验协议、Oracle、基线和成本计算
```

核心依赖可优先评估 `tokio`、`clap`、`serde`、`serde_json`、`toml`、`jsonschema`、`cel-interpreter`、`cap-std`、`globset`、`rusqlite`、`hmac`、`sha2`、`gix` 和成熟 MCP Rust SDK。选型以实际维护状态和接口适配为准，不为预设 crate 名单牺牲实现质量。

## 10. 验收与实验设计

### 10.1 固定协议

- 固定宿主版本、模型、提示词、工具集合、任务输入和判定 Oracle。
- 区分冷/热缓存，报告重复次数、方差、失败样本与异常值处理。
- 报告端到端 Token 与耗时，同时单独列出 VM 时间、MCP 开销和恢复协议开销。
- 业务检查失败的仓库必须进入正常测试集，避免只测健康仓库。
- 阈值在实验前冻结；未达标时记录 Pivot，不通过事后修改口径制造通过。

### 10.2 三条基线

- **Baseline A**：Codex 原生多轮执行完整任务。
- **Baseline B**：人工编写等效脚本或 Skill，包含其实现与维护成本。
- **System**：`tracejit`，计入编译、审阅、Guard 调优、误报处理、恢复和维护成本。

### 10.3 Gate 1：运行时是否值得继续

**Stage 1A**：完成一个纯原生只读技能、三个 MCP 方法、ticket 生命周期和真实 Codex 闭环。必须先通过单元、集成、故障注入和幂等重试测试。

**Stage 1B**：增加第二个种子技能，分别验证三项命题：

1. **快路径收益**：相对 Baseline A，在保持任务成功率不降低的前提下，预注册目标为端到端 Token 中位数至少降低 50%、耗时中位数至少降低 30%。
2. **恢复收益**：仅对达到检查点价值阈值的中后段 Deopt，目标为相对“无检查点从头恢复”的 Token 中位数至少降低 25%；同时报告全部 Deopt 的总体净收益。
3. **Guard 质量**：正常变体误 Deopt 率不高于 10%；预注册的 Guard 覆盖故障集不得出现静默错误结果；任务成功率不得显著低于基线。

以下是首轮工程目标而非既成事实。若快路径成立而恢复收益不成立，应保留 Guarded Runtime，砍掉通用 Deopt 恢复；若两者均不成立，则停止自动编译方向。

### 10.4 Gate 2：半自动编译是否值得继续

- 在人工标注轨迹集上分别报告切片建议 Precision、Recall 和 False-Deletion Rate；误删必须按严重程度分级。
- 目标为高风险步骤零静默误删，切片建议 Precision 不低于 90%。
- 至少一半预注册的重复任务能生成跨参数可用技能，否则缩小可编译任务类别。
- 相对 Baseline B，只有在 Guard、恢复、Schema、维护或启动成本上形成可量化优势，才继续发展自动编译器。

### 10.5 Gate 3：演化是否可靠

- 新版本必须通过全部历史回归和新增样本，目标回归通过率 100%。
- 报告未见变体泛化率、过度特化率和能力 Diff。
- 任一权限扩大必须重新审批；未通过回归的版本不得激活。
- 多宿主、写操作和 `SemanticHole` 不阻塞 Gate 1–3 的核心结论。

## 11. 成本模型与发布标准

对 `N` 次执行报告：

```text
Total(N) = Compile + Review + TuneAndMaintain(N)
         + N × [(1 - Pdeopt) × Fast + Pdeopt × Deopt]
```

其中 `Deopt` 必须包含 ticket 重验、宿主恢复、失效重跑和额外工具调用成本。分别计算相对原生 Agent 和人工脚本的盈亏平衡点，不预设一定在 `N = 5..10` 内回本。

发布前必须具备：

- 两个可复现的真实任务及公开实验协议；
- 正常、异常、超时、断连、重试和权限测试；
- 快路径、恢复路径和 Guard 质量的原始结果；
- 安全边界、已知限制、失败案例与适用任务说明；
- 可复现 Benchmark、架构文档和演示；
- `GPL-3.0-only` 许可文件及依赖许可检查。

## 12. 实施顺序与最终决策

1. 先定义 IR、结果分类、Cargo 支持契约和 Oracle。
2. 实现单技能本地 CLI，不急于接 MCP。
3. 完成 Guard、Outcome Check、环境指纹和故障注入。
4. 实现 MCP 三接口、幂等 ticket 与恢复结算。
5. 在真实 Codex 会话中测量快路径和恢复收益。
6. 根据 Gate 1 结果决定进入采集编译，或收缩为更简单的 Guarded Skill Runtime。

**最终成功标准不是功能数量，而是证明以下至少一项：**

- Guarded Runtime 能稳定降低高频只读任务的端到端成本；
- 中后段逻辑检查点能进一步降低环境不适用后的恢复成本；
- 半自动编译在真实摊销成本下比人工脚本更有综合优势。

未得到这些证据前，不扩展到写操作、多宿主或通用 Agent JIT。这个边界使项目既可以形成有价值的开源运行时，也能够在核心假设不成立时及时止损。
