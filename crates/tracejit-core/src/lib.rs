#[cfg(feature = "experimental")]
pub mod keyring;
#[cfg(feature = "experimental")]
mod lifecycle;
#[cfg(feature = "experimental")]
pub mod private_fs;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[cfg(feature = "experimental")]
pub use lifecycle::*;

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

#[cfg(feature = "experimental")]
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

#[cfg(feature = "experimental")]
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

#[cfg(feature = "experimental")]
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

#[cfg(feature = "experimental")]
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

#[cfg(feature = "experimental")]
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

#[cfg(feature = "experimental")]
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

#[cfg(feature = "experimental")]
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TicketState {
    DeoptIssued,
    ResumeValidated,
    RecoveryClosed,
    Invalidated,
    Expired,
}

#[cfg(feature = "experimental")]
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

#[cfg(feature = "experimental")]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResumeResult {
    pub state: TicketState,
    pub checkpoint: Option<Checkpoint>,
    pub remaining_goals: Vec<String>,
    pub contract: RecoveryContract,
    pub diagnostic: Option<String>,
}

#[cfg(feature = "experimental")]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecoveryContract {
    pub workspace_root: String,
    pub skill_id: String,
    pub read_only_recovery_required: bool,
    pub toctou_warning: String,
    pub closed_is_not_task_success: bool,
}

#[cfg(feature = "experimental")]
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HostOutcome {
    HostReportedCompleted,
    OracleValidated,
    HostReportedFailed,
    Abandoned,
}

#[cfg(feature = "experimental")]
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

#[cfg(feature = "experimental")]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CompleteResult {
    pub state: TicketState,
    pub host_outcome: HostOutcome,
    pub diagnostic: String,
}

#[cfg(feature = "experimental")]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExecuteRequest {
    pub skill_id: String,
    pub workspace_root: String,
    #[serde(default)]
    pub params: Value,
}

#[cfg(feature = "experimental")]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TicketRequest {
    pub ticket_id: String,
}

#[cfg(feature = "experimental")]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CompleteRequest {
    pub ticket_id: String,
    pub outcome: HostOutcome,
    pub result_summary: String,
}

#[cfg(feature = "experimental")]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ToolInfo {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
}

#[cfg(feature = "experimental")]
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
