pub mod keyring;
pub mod private_fs;

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::RwLock;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

static APPROVALS: RwLock<Option<BTreeSet<(String, u32)>>> = RwLock::new(None);
static HEALTH: RwLock<Option<BTreeMap<(String, u32), SkillHealth>>> = RwLock::new(None);

pub const DEFAULT_MAX_DEOPT_RATE: f64 = 0.20;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleState {
    Active,
    Quarantined,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SkillHealth {
    pub skill_id: String,
    pub version: u32,
    pub state: LifecycleState,
    pub executions: u64,
    pub deopts: u64,
    pub deopt_rate: f64,
    pub max_deopt_rate: f64,
    pub min_samples: u64,
}

pub struct LifecycleStore {
    connection: Connection,
}

impl LifecycleStore {
    pub fn open(data_directory: &Path) -> Result<Self, String> {
        private_fs::create_directory(data_directory).map_err(|error| error.to_string())?;
        let connection = Connection::open(data_directory.join("tracejit.db"))
            .map_err(|error| format!("Cannot open lifecycle database: {error}"))?;
        connection
            .busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|error| error.to_string())?;
        connection.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; CREATE TABLE IF NOT EXISTS skill_health (skill_id TEXT NOT NULL, version INTEGER NOT NULL, state TEXT NOT NULL CHECK(state IN ('active', 'quarantined')), executions INTEGER NOT NULL, deopts INTEGER NOT NULL, max_deopt_rate REAL NOT NULL, min_samples INTEGER NOT NULL, PRIMARY KEY(skill_id, version));")
            .map_err(|error| format!("Cannot initialize lifecycle database: {error}"))?;
        Ok(Self { connection })
    }

    pub fn activate(
        &mut self,
        skill_id: &str,
        version: u32,
        max_deopt_rate: f64,
        min_samples: u64,
    ) -> Result<(), String> {
        validate_health_policy(max_deopt_rate, min_samples)?;
        let transaction = self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| error.to_string())?;
        if transaction
            .query_row(
                "SELECT 1 FROM skill_health WHERE skill_id = ?1 AND version = ?2",
                params![skill_id, version],
                |_| Ok(()),
            )
            .optional()
            .map_err(|error| error.to_string())?
            .is_some()
        {
            return Err("This skill version already has persistent lifecycle state.".into());
        }
        let min_samples = i64::try_from(min_samples).map_err(|_| {
            "The minimum sample count exceeds the SQLite integer range.".to_string()
        })?;
        transaction.execute("INSERT INTO skill_health (skill_id, version, state, executions, deopts, max_deopt_rate, min_samples) VALUES (?1, ?2, 'active', 0, 0, ?3, ?4)", params![skill_id, version, max_deopt_rate, min_samples]).map_err(|error| error.to_string())?;
        transaction.commit().map_err(|error| error.to_string())?;
        self.sync_process()
    }

    pub fn health(&self, skill_id: &str, version: u32) -> Result<Option<SkillHealth>, String> {
        self.connection
            .query_row(
                "SELECT ?1, ?2, state, executions, deopts, max_deopt_rate, min_samples FROM skill_health WHERE skill_id = ?1 AND version = ?2",
                params![skill_id, version],
                |row| health_from_row(skill_id, version, row),
            )
            .optional()
            .map_err(|error| error.to_string())
    }

    pub fn latest_version(&self, skill_id: &str) -> Result<Option<u32>, String> {
        self.connection
            .query_row(
                "SELECT MAX(version) FROM skill_health WHERE skill_id = ?1",
                params![skill_id],
                |row| row.get::<_, Option<u32>>(0),
            )
            .map_err(|error| error.to_string())
    }

    pub fn health_versions(&self, skill_id: &str) -> Result<Vec<SkillHealth>, String> {
        let mut statement = self.connection.prepare("SELECT '' AS skill_id, version, state, executions, deopts, max_deopt_rate, min_samples FROM skill_health WHERE skill_id = ?1 ORDER BY version").map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([skill_id], |row| {
                let version = row.get::<_, u32>(1)?;
                health_from_row(skill_id, version, row)
            })
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())
    }

    pub fn quarantine(&self, skill_id: &str, version: u32) -> Result<SkillHealth, String> {
        let changed = self.connection.execute("UPDATE skill_health SET state = 'quarantined' WHERE skill_id = ?1 AND version = ?2", params![skill_id, version]).map_err(|error| error.to_string())?;
        if changed == 0 {
            return Err("Unknown evolved skill version.".into());
        }
        self.sync_process()?;
        self.health(skill_id, version)?
            .ok_or_else(|| "Persistent lifecycle state disappeared after quarantine.".to_string())
    }

    pub fn record_execution(
        &mut self,
        skill_id: &str,
        version: u32,
        status: ResultStatus,
    ) -> Result<Option<SkillHealth>, String> {
        let transaction = self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| error.to_string())?;
        let Some(mut health) = transaction
            .query_row(
                "SELECT ?1, ?2, state, executions, deopts, max_deopt_rate, min_samples FROM skill_health WHERE skill_id = ?1 AND version = ?2",
                params![skill_id, version],
                |row| health_from_row(skill_id, version, row),
            )
            .optional()
            .map_err(|error| error.to_string())?
        else {
            transaction.commit().map_err(|error| error.to_string())?;
            return Ok(None);
        };
        if health.state != LifecycleState::Quarantined {
            health.executions = health
                .executions
                .checked_add(1)
                .ok_or_else(|| "Skill execution count overflow.".to_string())?;
            if health.executions > i64::MAX as u64 {
                return Err("Skill execution count exceeds the SQLite integer range.".into());
            }
            if matches!(
                status,
                ResultStatus::FallbackRequired | ResultStatus::DeoptIssued
            ) {
                health.deopts = health
                    .deopts
                    .checked_add(1)
                    .ok_or_else(|| "Skill Deopt count overflow.".to_string())?;
            }
            health.deopt_rate = health.deopts as f64 / health.executions as f64;
            if health.executions >= health.min_samples && health.deopt_rate >= health.max_deopt_rate
            {
                health.state = LifecycleState::Quarantined;
            }
            transaction.execute("UPDATE skill_health SET state = ?3, executions = ?4, deopts = ?5 WHERE skill_id = ?1 AND version = ?2", params![skill_id, version, lifecycle_name(health.state), health.executions as i64, health.deopts as i64]).map_err(|error| error.to_string())?;
        }
        transaction.commit().map_err(|error| error.to_string())?;
        self.sync_process()?;
        Ok(Some(health))
    }

    pub fn sync_process(&self) -> Result<(), String> {
        let mut statement = self
            .connection
            .prepare("SELECT skill_id, version, state, executions, deopts, max_deopt_rate, min_samples FROM skill_health")
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([], |row| {
                let skill_id = row.get::<_, String>(0)?;
                let version = row.get::<_, u32>(1)?;
                let mut health = health_from_row(&skill_id, version, row)?;
                health.state = lifecycle_state(&row.get::<_, String>(2)?)?;
                Ok(health)
            })
            .map_err(|error| error.to_string())?;
        let health = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        for health in &health {
            if health.version < 2
                || !matches!(
                    health.skill_id.as_str(),
                    RUST_WORKSPACE_PREFLIGHT | REPO_CI_COMPLIANCE
                )
            {
                return Err(
                    "Persistent lifecycle state names an unsupported skill version.".into(),
                );
            }
            if health.deopts > health.executions
                || !health.max_deopt_rate.is_finite()
                || !(0.0..=1.0).contains(&health.max_deopt_rate)
            {
                return Err("Persistent lifecycle counters or policy are invalid.".into());
            }
        }
        let mut registry = HEALTH
            .write()
            .map_err(|_| "Skill health registry is unavailable.".to_string())?;
        let mut approvals = APPROVALS
            .write()
            .map_err(|_| "Approval registry is unavailable.".to_string())?;
        *registry = Some(
            health
                .iter()
                .map(|health| ((health.skill_id.clone(), health.version), health.clone()))
                .collect(),
        );
        *approvals = Some(
            health
                .into_iter()
                .map(|health| (health.skill_id, health.version))
                .collect(),
        );
        Ok(())
    }
}

fn health_from_row(
    skill_id: &str,
    version: u32,
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<SkillHealth> {
    let executions = nonnegative_count(row.get::<_, i64>(3)?)?;
    let deopts = nonnegative_count(row.get::<_, i64>(4)?)?;
    Ok(SkillHealth {
        skill_id: skill_id.into(),
        version,
        state: lifecycle_state(&row.get::<_, String>(2)?)?,
        executions,
        deopts,
        deopt_rate: if executions == 0 {
            0.0
        } else {
            deopts as f64 / executions as f64
        },
        max_deopt_rate: row.get(5)?,
        min_samples: positive_count(row.get::<_, i64>(6)?)?,
    })
}

fn nonnegative_count(value: i64) -> rusqlite::Result<u64> {
    u64::try_from(value).map_err(|_| rusqlite::Error::InvalidQuery)
}

fn positive_count(value: i64) -> rusqlite::Result<u64> {
    (value > 0)
        .then_some(value as u64)
        .ok_or(rusqlite::Error::InvalidQuery)
}

fn lifecycle_state(state: &str) -> rusqlite::Result<LifecycleState> {
    match state {
        "active" => Ok(LifecycleState::Active),
        "quarantined" => Ok(LifecycleState::Quarantined),
        _ => Err(rusqlite::Error::InvalidQuery),
    }
}

fn lifecycle_name(state: LifecycleState) -> &'static str {
    match state {
        LifecycleState::Active => "active",
        LifecycleState::Quarantined => "quarantined",
    }
}

fn validate_health_policy(max_deopt_rate: f64, min_samples: u64) -> Result<(), String> {
    if !max_deopt_rate.is_finite() || !(0.0..=1.0).contains(&max_deopt_rate) || min_samples == 0 {
        return Err("The Deopt threshold must be in [0, 1] with a positive sample window.".into());
    }
    Ok(())
}

pub fn activate_template(
    skill_id: &str,
    version: u32,
    max_deopt_rate: f64,
    min_samples: u64,
) -> Result<(), String> {
    if !max_deopt_rate.is_finite() || !(0.0..=1.0).contains(&max_deopt_rate) {
        return Err("max_deopt_rate must be between zero and one.".into());
    }
    approve_template(skill_id, version)?;
    let mut guard = HEALTH
        .write()
        .map_err(|_| "Skill health registry is unavailable.".to_string())?;
    let key = (skill_id.into(), version);
    if guard
        .get_or_insert_with(BTreeMap::new)
        .get(&key)
        .is_some_and(|health| health.state == LifecycleState::Quarantined)
    {
        return Err("A quarantined skill version cannot be reactivated.".into());
    }
    guard
        .get_or_insert_with(BTreeMap::new)
        .entry(key)
        .or_insert_with(|| SkillHealth {
            skill_id: skill_id.into(),
            version,
            state: LifecycleState::Active,
            executions: 0,
            deopts: 0,
            deopt_rate: 0.0,
            max_deopt_rate,
            min_samples,
        });
    Ok(())
}

pub fn record_execution(
    skill_id: &str,
    version: u32,
    status: ResultStatus,
) -> Result<Option<SkillHealth>, String> {
    let mut guard = HEALTH
        .write()
        .map_err(|_| "Skill health registry is unavailable.".to_string())?;
    let Some(health) = guard
        .get_or_insert_with(BTreeMap::new)
        .get_mut(&(skill_id.into(), version))
    else {
        return Ok(None);
    };
    if health.state == LifecycleState::Quarantined {
        return Ok(Some(health.clone()));
    }
    health.executions += 1;
    if matches!(
        status,
        ResultStatus::FallbackRequired | ResultStatus::DeoptIssued
    ) {
        health.deopts += 1;
    }
    health.deopt_rate = health.deopts as f64 / health.executions as f64;
    if health.executions >= health.min_samples && health.deopt_rate >= health.max_deopt_rate {
        health.state = LifecycleState::Quarantined;
    }
    Ok(Some(health.clone()))
}

pub fn skill_health(skill_id: &str, version: u32) -> Option<SkillHealth> {
    HEALTH
        .read()
        .ok()?
        .as_ref()?
        .get(&(skill_id.into(), version))
        .cloned()
}

pub fn skill_health_versions(skill_id: &str) -> Vec<SkillHealth> {
    let Ok(guard) = HEALTH.read() else {
        return Vec::new();
    };
    guard
        .as_ref()
        .into_iter()
        .flat_map(|health| health.values())
        .filter(|health| health.skill_id == skill_id)
        .cloned()
        .collect()
}

pub fn quarantine_template(skill_id: &str, version: u32) -> Result<(), String> {
    let mut guard = HEALTH
        .write()
        .map_err(|_| "Skill health registry is unavailable.".to_string())?;
    if let Some(health) = guard
        .get_or_insert_with(BTreeMap::new)
        .get_mut(&(skill_id.into(), version))
    {
        health.state = LifecycleState::Quarantined;
    }
    Ok(())
}

pub fn approve_template(skill_id: &str, version: u32) -> Result<(), String> {
    let mut guard = APPROVALS
        .write()
        .map_err(|_| "Approval registry is unavailable.".to_string())?;
    guard
        .get_or_insert_with(BTreeSet::new)
        .insert((skill_id.into(), version));
    Ok(())
}

pub fn template_approved(skill_id: &str, version: u32) -> bool {
    if matches!(skill_id, RUST_WORKSPACE_PREFLIGHT | REPO_CI_COMPLIANCE) && version == 1 {
        return true;
    }
    if HEALTH.read().ok().and_then(|guard| {
        guard.as_ref().and_then(|health| {
            health
                .get(&(skill_id.into(), version))
                .map(|health| health.state == LifecycleState::Quarantined)
        })
    }) == Some(true)
    {
        return false;
    }
    APPROVALS
        .read()
        .ok()
        .and_then(|guard| {
            guard
                .as_ref()
                .map(|approvals| approvals.contains(&(skill_id.into(), version)))
        })
        .unwrap_or(false)
}

pub const RUST_WORKSPACE_PREFLIGHT: &str = "rust_workspace_preflight";
pub const REPO_CI_COMPLIANCE: &str = "repo_ci_compliance";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SkillIr {
    pub id: String,
    pub version: u32,
    pub input_schema: Value,
    pub output_schema: Value,
    pub applicability: Vec<Guard>,
    pub steps: Vec<IrStep>,
    pub capabilities: CapabilityManifest,
    pub recovery_policy: RecoveryPolicy,
    pub known_limitations: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IrStep {
    pub id: String,
    pub op: StepOp,
    pub execution_guards: Vec<Guard>,
    pub outcome_checks: Vec<OutcomeCheck>,
    pub reads: ReadDeclaration,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StepOp {
    GitState,
    RootManifest,
    MemberManifests,
    LockAudit,
    AssembleReport,
    CiWorkflows,
    CiCompliance,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Guard {
    pub id: String,
    pub category: GuardCategory,
    pub kind: GuardKind,
    pub description: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GuardCategory {
    Applicability,
    Execution,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GuardKind {
    CargoWorkspace,
    SupportedCargoSemantics,
    GithubActionsCi,
    ToolCompleted,
    OutputSchema,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OutcomeCheck {
    pub id: String,
    pub kind: OutcomeCheckKind,
    pub required: bool,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeCheckKind {
    LockfilePresent,
    MemberMetadata,
    ConsistentVersions,
    ConsistentLicenses,
    DeclaredPathDependenciesExist,
    ExternalDependenciesReviewed,
    RequiredWorkflows,
    RequiredTriggers,
    DeclaredCiRules,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadDeclaration {
    pub files: Vec<String>,
    pub globs: Vec<String>,
    pub directories: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CapabilityManifest {
    pub filesystem: ReadDeclaration,
    pub git_read_only: bool,
    pub process: bool,
    pub network: bool,
    pub writes: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecoveryPolicy {
    pub min_completed_steps: usize,
    pub min_read_bytes: u64,
    pub min_read_files: usize,
    pub ttl_seconds: u64,
}

impl Default for RecoveryPolicy {
    fn default() -> Self {
        Self {
            min_completed_steps: 3,
            min_read_bytes: 1_024,
            min_read_files: 2,
            ttl_seconds: 900,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ResultStatus {
    FastResult,
    FallbackRequired,
    DeoptIssued,
    ExecutionError,
    InvalidParams,
    CapabilityDenied,
}

impl ResultStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FastResult => "fast_result",
            Self::FallbackRequired => "fallback_required",
            Self::DeoptIssued => "deopt_issued",
            Self::ExecutionError => "execution_error",
            Self::InvalidParams => "invalid_params",
            Self::CapabilityDenied => "capability_denied",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ExecuteResult {
    FastResult {
        skill_id: String,
        skill_version: u32,
        result: Value,
        metrics: ExecutionMetrics,
    },
    FallbackRequired {
        skill_id: String,
        reason: DeoptReason,
        completed_steps: Vec<String>,
    },
    DeoptIssued {
        skill_id: String,
        ticket_id: String,
        expires_at: String,
        reason: DeoptReason,
        completed_steps: Vec<String>,
        remaining_goals: Vec<String>,
    },
    ExecutionError {
        skill_id: String,
        code: String,
        diagnostic: String,
    },
    InvalidParams {
        diagnostic: String,
    },
    CapabilityDenied {
        capability: String,
        diagnostic: String,
    },
}

impl ExecuteResult {
    pub fn status(&self) -> ResultStatus {
        match self {
            Self::FastResult { .. } => ResultStatus::FastResult,
            Self::FallbackRequired { .. } => ResultStatus::FallbackRequired,
            Self::DeoptIssued { .. } => ResultStatus::DeoptIssued,
            Self::ExecutionError { .. } => ResultStatus::ExecutionError,
            Self::InvalidParams { .. } => ResultStatus::InvalidParams,
            Self::CapabilityDenied { .. } => ResultStatus::CapabilityDenied,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExecutionMetrics {
    pub completed_steps: usize,
    pub files_read: usize,
    pub bytes_read: u64,
    pub checkpoint_worth_issuing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeoptReason {
    pub category: GuardCategory,
    pub guard_id: String,
    pub diagnostic: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvFingerprint {
    pub git_head: Option<String>,
    pub worktree_digest: Option<String>,
    pub read_set: BTreeMap<String, String>,
    pub glob_digests: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Checkpoint {
    pub skill_id: String,
    pub skill_version: u32,
    pub fingerprint: EnvFingerprint,
    pub completed_steps: Vec<CompletedStep>,
    pub remaining_goals: Vec<String>,
    pub read_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CompletedStep {
    pub id: String,
    pub summary: Value,
    pub reads: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecoveryTicket {
    pub ticket_id: String,
    pub session_id: String,
    pub workspace_root: String,
    pub skill_id: String,
    pub state: TicketState,
    pub expires_at: String,
    pub checkpoint: Checkpoint,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TicketState {
    DeoptIssued,
    ResumeValidated,
    RecoveryClosed,
    Invalidated,
    Expired,
}

impl TicketState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DeoptIssued => "deopt_issued",
            Self::ResumeValidated => "resume_validated",
            Self::RecoveryClosed => "recovery_closed",
            Self::Invalidated => "invalidated",
            Self::Expired => "expired",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResumeResult {
    pub state: TicketState,
    pub checkpoint: Option<Checkpoint>,
    pub remaining_goals: Vec<String>,
    pub contract: RecoveryContract,
    pub diagnostic: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecoveryContract {
    pub workspace_root: String,
    pub skill_id: String,
    pub read_only_recovery_required: bool,
    pub toctou_warning: String,
    pub closed_is_not_task_success: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HostOutcome {
    HostReportedCompleted,
    OracleValidated,
    HostReportedFailed,
    Abandoned,
}

impl HostOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HostReportedCompleted => "host_reported_completed",
            Self::OracleValidated => "oracle_validated",
            Self::HostReportedFailed => "host_reported_failed",
            Self::Abandoned => "abandoned",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CompleteResult {
    pub state: TicketState,
    pub host_outcome: HostOutcome,
    pub diagnostic: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExecuteRequest {
    pub skill_id: String,
    pub workspace_root: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TicketRequest {
    pub ticket_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CompleteRequest {
    pub ticket_id: String,
    pub outcome: HostOutcome,
    pub result_summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ToolInfo {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
}

#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    #[error("ticket not found")]
    TicketNotFound,
    #[error("ticket is bound to another MCP session")]
    WrongSession,
    #[error("ticket has expired")]
    Expired,
    #[error("ticket is in state {0}; the requested transition is not allowed")]
    InvalidState(String),
    #[error("the same ticket cannot be completed with a different request")]
    ConflictingRequest,
    #[error("recorded workspace dependencies have changed")]
    Invalidated,
}
