use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rand::Rng;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tracejit_core::{
    Checkpoint, CompleteRequest, CompleteResult, EnvFingerprint, ExecuteRequest, ExecuteResult,
    LifecycleStore, RecoveryContract, ResumeResult, SkillHealth, TicketState,
};
use tracejit_vm::{VmOutcome, canonical_workspace, checkpoint_worth_issuing, execute_local};

use crate::security::{Keyring, redact};

struct Telemetry<'a> {
    event: &'a str,
    skill_id: &'a str,
    ticket_id: Option<&'a str>,
    status: &'a str,
    diagnostic: Option<&'a str>,
    metadata: Value,
}

#[derive(Debug, Serialize, Deserialize)]
struct StoredTicket {
    session_id: String,
    workspace_root: String,
    skill_id: String,
    state: TicketState,
    expires_at_unix: u64,
    checkpoint: Checkpoint,
    fingerprint_key_id: String,
    resume_response: Option<ResumeResult>,
    complete_request_hmac: Option<String>,
    complete_response: Option<CompleteResult>,
}

pub struct Store {
    connection: Connection,
    lifecycle: LifecycleStore,
    keys: Keyring,
    ttl: Duration,
}

impl Store {
    pub fn open(data_directory: &Path) -> Result<Self, String> {
        Self::open_with_ttl(data_directory, Duration::from_secs(900))
    }

    pub fn open_with_ttl(data_directory: &Path, ttl: Duration) -> Result<Self, String> {
        std::fs::create_dir_all(data_directory).map_err(|error| error.to_string())?;
        crate::security::protect_directory(data_directory)?;
        let database_path = data_directory.join("tracejit.db");
        let connection = Connection::open(&database_path)
            .map_err(|error| format!("Cannot open recovery database: {error}"))?;
        connection
            .busy_timeout(Duration::from_secs(5))
            .map_err(|error| error.to_string())?;
        connection.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL; CREATE TABLE IF NOT EXISTS tickets (id TEXT PRIMARY KEY, created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL, state TEXT NOT NULL, session_id TEXT NOT NULL, workspace_root TEXT NOT NULL, skill_id TEXT NOT NULL, payload TEXT NOT NULL); CREATE INDEX IF NOT EXISTS tickets_expiry ON tickets(expires_at); CREATE TABLE IF NOT EXISTS telemetry (id INTEGER PRIMARY KEY, created_at INTEGER NOT NULL, session_hmac TEXT NOT NULL, event TEXT NOT NULL, skill_id TEXT NOT NULL, ticket_prefix TEXT, status TEXT, diagnostic_preview TEXT, metadata TEXT NOT NULL);").map_err(|error| format!("Cannot initialize recovery database: {error}"))?;
        let keys = Keyring::load_or_create(&data_directory.join("keys"))?;
        crate::security::protect_directory(&data_directory.join("keys"))?;
        let lifecycle = LifecycleStore::open(data_directory)?;
        lifecycle.sync_process()?;
        let mut store = Self {
            connection,
            lifecycle,
            keys,
            ttl,
        };
        store.expire_due()?;
        crate::security::protect_directory(data_directory)?;
        Ok(store)
    }

    pub fn execute(&mut self, session_id: &str, request: ExecuteRequest) -> ExecuteResult {
        if let Err(error) = self.lifecycle.sync_process() {
            return ExecuteResult::ExecutionError {
                skill_id: request.skill_id,
                code: "lifecycle_read_failed".into(),
                diagnostic: error,
            };
        }
        let requested_skill = request.skill_id.clone();
        let (skill, outcome) = match execute_local(&request) {
            Ok(outcome) => outcome,
            Err(result) => {
                let result = *result;
                self.telemetry(
                    session_id,
                    Telemetry {
                        event: "execute",
                        skill_id: &request.skill_id,
                        ticket_id: None,
                        status: result.status().as_str(),
                        diagnostic: None,
                        metadata: serde_json::json!({}),
                    },
                );
                return result;
            }
        };
        let skill_version = skill.version;
        let result = match outcome {
            VmOutcome::Completed { result, metrics } => {
                self.telemetry(session_id, Telemetry { event: "execute", skill_id: &skill.id, ticket_id: None, status: "fast_result", diagnostic: None, metadata: serde_json::json!({"metrics": metrics, "checks_passed": result.get("release_ready").or_else(|| result.get("compliant"))}) });
                ExecuteResult::FastResult {
                    skill_id: skill.id,
                    skill_version: skill.version,
                    result,
                    metrics,
                }
            }
            VmOutcome::Deopt(deopt)
                if !checkpoint_worth_issuing(&deopt.checkpoint, &skill.recovery_policy) =>
            {
                let tracejit_vm::DeoptOutcome {
                    reason,
                    checkpoint,
                    metrics,
                } = *deopt;
                self.telemetry(
                    session_id,
                    Telemetry {
                        event: "execute",
                        skill_id: &skill.id,
                        ticket_id: None,
                        status: "fallback_required",
                        diagnostic: Some(&reason.diagnostic),
                        metadata: serde_json::json!({"metrics": metrics}),
                    },
                );
                ExecuteResult::FallbackRequired {
                    skill_id: skill.id,
                    reason,
                    completed_steps: checkpoint
                        .completed_steps
                        .into_iter()
                        .map(|step| step.id)
                        .collect(),
                }
            }
            VmOutcome::Deopt(deopt) => {
                let tracejit_vm::DeoptOutcome {
                    reason,
                    checkpoint,
                    metrics,
                } = *deopt;
                let root = match canonical_workspace(&request.workspace_root) {
                    Ok(root) => root,
                    Err(diagnostic) => return ExecuteResult::InvalidParams { diagnostic },
                };
                match self.issue(
                    session_id,
                    root.display().to_string(),
                    checkpoint.clone(),
                    skill.recovery_policy.ttl_seconds.min(self.ttl.as_secs()),
                ) {
                    Ok((ticket_id, expires_at)) => {
                        self.telemetry(
                            session_id,
                            Telemetry {
                                event: "execute",
                                skill_id: &skill.id,
                                ticket_id: Some(&ticket_id),
                                status: "deopt_issued",
                                diagnostic: Some(&reason.diagnostic),
                                metadata: serde_json::json!({"metrics": metrics}),
                            },
                        );
                        ExecuteResult::DeoptIssued {
                            skill_id: skill.id,
                            ticket_id,
                            expires_at,
                            reason,
                            completed_steps: checkpoint
                                .completed_steps
                                .into_iter()
                                .map(|step| step.id)
                                .collect(),
                            remaining_goals: checkpoint.remaining_goals,
                        }
                    }
                    Err(diagnostic) => ExecuteResult::ExecutionError {
                        skill_id: skill.id,
                        code: "ticket_issue_failed".into(),
                        diagnostic,
                    },
                }
            }
        };
        if let Err(error) =
            self.lifecycle
                .record_execution(&requested_skill, skill_version, result.status())
        {
            return ExecuteResult::ExecutionError {
                skill_id: requested_skill,
                code: "lifecycle_update_failed".into(),
                diagnostic: error,
            };
        }
        result
    }

    pub fn health(&self, skill: &str) -> Result<Vec<SkillHealth>, String> {
        self.lifecycle.health_versions(skill)
    }

    pub fn quarantine(&self, skill: &str, version: u32) -> Result<SkillHealth, String> {
        self.lifecycle.quarantine(skill, version)
    }

    fn issue(
        &mut self,
        session_id: &str,
        workspace_root: String,
        mut checkpoint: Checkpoint,
        ttl_seconds: u64,
    ) -> Result<(String, String), String> {
        checkpoint.fingerprint = self.protect_fingerprint(checkpoint.fingerprint)?;
        let ticket_id = generate_ticket();
        let now = now_unix()?;
        let expires_at_unix = now + ttl_seconds;
        let ticket = StoredTicket {
            session_id: session_id.into(),
            workspace_root,
            skill_id: checkpoint.skill_id.clone(),
            state: TicketState::DeoptIssued,
            expires_at_unix,
            checkpoint,
            fingerprint_key_id: self.keys.key_id().into(),
            resume_response: None,
            complete_request_hmac: None,
            complete_response: None,
        };
        self.connection.execute("INSERT INTO tickets (id, created_at, expires_at, state, session_id, workspace_root, skill_id, payload) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)", params![ticket_id, now as i64, expires_at_unix as i64, TicketState::DeoptIssued.as_str(), session_id, ticket.workspace_root, ticket.skill_id, serde_json::to_string(&ticket).map_err(|error| error.to_string())?]).map_err(|error| error.to_string())?;
        Ok((ticket_id, format_time(expires_at_unix)?))
    }

    pub fn resume(&mut self, session_id: &str, ticket_id: &str) -> Result<ResumeResult, String> {
        let mut ticket = self
            .load_authorized(session_id, ticket_id)
            .map_err(|error| {
                if error.starts_with("Ticket is in state expired") {
                    "ticket_expired".into()
                } else {
                    error
                }
            })?;
        if let Some(response) = &ticket.resume_response {
            return Ok(response.clone());
        }
        if ticket.state != TicketState::DeoptIssued {
            return Err(format!(
                "Ticket is in state {}; resume is not allowed.",
                ticket.state.as_str()
            ));
        }
        let checkpoint = ticket.checkpoint.clone();
        match self.revalidate(&ticket) {
            Ok(differences) if differences.is_empty() => {
                let response = ResumeResult {
                    state: TicketState::ResumeValidated,
                    checkpoint: Some(checkpoint),
                    remaining_goals: ticket.checkpoint.remaining_goals.clone(),
                    contract: RecoveryContract {
                        workspace_root: ticket.workspace_root.clone(),
                        skill_id: ticket.skill_id.clone(),
                        read_only_recovery_required: true,
                        toctou_warning: "Revalidation reduces staleness risk but cannot eliminate the window before later host reads. Do not modify the workspace during recovery.".into(),
                        closed_is_not_task_success: true,
                    },
                    diagnostic: None,
                };
                ticket.state = TicketState::ResumeValidated;
                ticket.resume_response = Some(response.clone());
                self.cas_save(ticket_id, TicketState::DeoptIssued, &ticket)?;
                self.telemetry(
                    session_id,
                    Telemetry {
                        event: "resume",
                        skill_id: &ticket.skill_id,
                        ticket_id: Some(ticket_id),
                        status: "resume_validated",
                        diagnostic: None,
                        metadata: serde_json::json!({}),
                    },
                );
                Ok(response)
            }
            Ok(differences) => {
                let diagnostic = differences.join(" ");
                ticket.state = TicketState::Invalidated;
                self.cas_save(ticket_id, TicketState::DeoptIssued, &ticket)?;
                self.telemetry(
                    session_id,
                    Telemetry {
                        event: "resume",
                        skill_id: &ticket.skill_id,
                        ticket_id: Some(ticket_id),
                        status: "invalidated",
                        diagnostic: Some(&diagnostic),
                        metadata: serde_json::json!({}),
                    },
                );
                Ok(ResumeResult {
                    state: TicketState::Invalidated,
                    checkpoint: None,
                    remaining_goals: ticket.checkpoint.remaining_goals.clone(),
                    contract: contract(&ticket),
                    diagnostic: Some(diagnostic),
                })
            }
            Err(diagnostic) => Err(format!(
                "Environment revalidation failed without authorization: {diagnostic}"
            )),
        }
    }

    pub fn complete(
        &mut self,
        session_id: &str,
        request: CompleteRequest,
    ) -> Result<CompleteResult, String> {
        let mut ticket = self.load_authorized(session_id, &request.ticket_id)?;
        let serialized_request =
            serde_json::to_string(&request).map_err(|error| error.to_string())?;
        let request_hmac = self
            .keys
            .hmac_with_key(&ticket.fingerprint_key_id, &serialized_request)?;
        if let Some(response) = &ticket.complete_response {
            return if ticket.complete_request_hmac.as_deref() == Some(&request_hmac) {
                Ok(response.clone())
            } else {
                Err("The same ticket cannot be completed with a different request.".into())
            };
        }
        if ticket.state != TicketState::ResumeValidated {
            return Err(format!(
                "Ticket is in state {}; complete is not allowed.",
                ticket.state.as_str()
            ));
        }
        let (state, diagnostic) = match self.revalidate(&ticket) {
            Ok(differences) if differences.is_empty() => (TicketState::RecoveryClosed, "Recovery settled; this does not verify the host's conclusion or certify task success.".into()),
            Ok(differences) => (TicketState::Invalidated, format!("Recorded dependencies changed before settlement: {}", differences.join(" "))),
            Err(diagnostic) => return Err(format!("Settlement revalidation failed without authorization: {diagnostic}")),
        };
        let response = CompleteResult {
            state,
            host_outcome: request.outcome,
            diagnostic,
        };
        ticket.state = state;
        ticket.complete_request_hmac = Some(request_hmac);
        ticket.complete_response = Some(response.clone());
        self.cas_save(&request.ticket_id, TicketState::ResumeValidated, &ticket)?;
        self.telemetry(session_id, Telemetry { event: "complete", skill_id: &ticket.skill_id, ticket_id: Some(&request.ticket_id), status: state.as_str(), diagnostic: None, metadata: serde_json::json!({"host_outcome": request.outcome.as_str(), "summary_hmac": self.keys.hmac(&request.result_summary), "task_success_certified": false}) });
        Ok(response)
    }

    fn load_authorized(
        &mut self,
        session_id: &str,
        ticket_id: &str,
    ) -> Result<StoredTicket, String> {
        self.expire_due()?;
        if ticket_id.len() != 32 || !ticket_id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("Ticket not found.".into());
        }
        let mut statement = self
            .connection
            .prepare("SELECT payload FROM tickets WHERE id = ?1")
            .map_err(|error| error.to_string())?;
        let payload = statement
            .query_row([ticket_id], |row| row.get::<_, String>(0))
            .optional()
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "Ticket not found.".to_string())?;
        let ticket: StoredTicket = serde_json::from_str(&payload)
            .map_err(|error| format!("Stored ticket is invalid: {error}"))?;
        if ticket.session_id != session_id {
            return Err("Ticket is bound to another MCP session.".into());
        }
        if ticket.state == TicketState::Expired {
            return Err(
                "Ticket is in state expired; the requested transition is not allowed.".into(),
            );
        }
        Ok(ticket)
    }

    fn cas_save(
        &mut self,
        ticket_id: &str,
        previous: TicketState,
        ticket: &StoredTicket,
    ) -> Result<(), String> {
        let transaction = self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| error.to_string())?;
        let changed = transaction
            .execute(
                "UPDATE tickets SET state = ?1, payload = ?2 WHERE id = ?3 AND state = ?4",
                params![
                    ticket.state.as_str(),
                    serde_json::to_string(ticket).map_err(|error| error.to_string())?,
                    ticket_id,
                    previous.as_str()
                ],
            )
            .map_err(|error| error.to_string())?;
        if changed != 1 {
            return Err(
                "Ticket transition lost a compare-and-swap race; retry the request.".into(),
            );
        }
        transaction.commit().map_err(|error| error.to_string())
    }

    fn expire_due(&mut self) -> Result<(), String> {
        let now = now_unix()?;
        let transaction = self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| error.to_string())?;
        let expired = {
            let mut statement = transaction
                .prepare("SELECT id, payload FROM tickets WHERE expires_at <= ?1 AND state IN ('deopt_issued', 'resume_validated')")
                .map_err(|error| error.to_string())?;
            statement
                .query_map([now as i64], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(|error| error.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| error.to_string())?
        };
        for (id, payload) in expired {
            let mut ticket: StoredTicket =
                serde_json::from_str(&payload).map_err(|error| error.to_string())?;
            ticket.state = TicketState::Expired;
            ticket.checkpoint.completed_steps.clear();
            ticket.checkpoint.fingerprint = EnvFingerprint::default();
            ticket.resume_response = None;
            transaction
                .execute(
                    "UPDATE tickets SET state = 'expired', payload = ?1 WHERE id = ?2 AND state IN ('deopt_issued', 'resume_validated')",
                    params![
                        serde_json::to_string(&ticket).map_err(|error| error.to_string())?,
                        id
                    ],
                )
                .map_err(|error| error.to_string())?;
        }
        transaction.commit().map_err(|error| error.to_string())
    }

    fn protect_fingerprint(
        &self,
        mut fingerprint: EnvFingerprint,
    ) -> Result<EnvFingerprint, String> {
        let mut protected = BTreeMap::new();
        for (path, digest) in fingerprint.read_set {
            protected.insert(path, self.keys.hmac(&digest));
        }
        fingerprint.read_set = protected;
        let read_set = fingerprint.read_set.clone();
        for (pattern, digest) in &mut fingerprint.glob_digests {
            *digest = read_set
                .get(&format!("glob:{pattern}"))
                .cloned()
                .unwrap_or_else(|| self.keys.hmac(digest));
        }
        Ok(fingerprint)
    }

    fn revalidate(&self, ticket: &StoredTicket) -> Result<Vec<String>, String> {
        let current = tracejit_vm::fingerprint_dependencies(
            Path::new(&ticket.workspace_root),
            &ticket.checkpoint.fingerprint,
        )?;
        if current.git_head != ticket.checkpoint.fingerprint.git_head {
            return Ok(vec!["Git HEAD changed.".into()]);
        }
        if current.worktree_digest != ticket.checkpoint.fingerprint.worktree_digest {
            return Ok(vec!["Tracked worktree status changed.".into()]);
        }
        let mut differences = Vec::new();
        for (path, digest) in &current.read_set {
            if self
                .keys
                .hmac_with_key(&ticket.fingerprint_key_id, digest)?
                != ticket.checkpoint.fingerprint.read_set[path]
            {
                differences.push(format!("Recorded dependency changed: {path}"));
            }
        }
        Ok(differences)
    }

    fn telemetry(&self, session_id: &str, entry: Telemetry<'_>) {
        let Telemetry {
            event,
            skill_id,
            ticket_id,
            status,
            diagnostic,
            metadata,
        } = entry;
        let session_hmac = self.keys.hmac(session_id);
        let preview = diagnostic.map(|text| redact(text).chars().take(160).collect::<String>());
        let _ = self.connection.execute("INSERT INTO telemetry (created_at, session_hmac, event, skill_id, ticket_prefix, status, diagnostic_preview, metadata) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)", params![now_unix().unwrap_or(0) as i64, session_hmac, event, skill_id, ticket_id.map(|id| &id[..8]), status, preview, metadata.to_string()]);
    }

    pub fn inspect(&self, ticket_id: &str) -> Result<Value, String> {
        let mut statement = self.connection.prepare("SELECT state, session_id, workspace_root, skill_id, expires_at FROM tickets WHERE id = ?1").map_err(|error| error.to_string())?;
        statement.query_row([ticket_id], |row| {
            Ok(serde_json::json!({"ticket_prefix": &ticket_id[..8.min(ticket_id.len())], "state": row.get::<_, String>(0)?, "session_hmac": self.keys.hmac(&row.get::<_, String>(1)?), "workspace_root": row.get::<_, String>(2)?, "skill_id": row.get::<_, String>(3)?, "expires_at": format_time(row.get::<_, i64>(4)? as u64).unwrap_or_default()}))
        }).optional().map_err(|error| error.to_string())?.ok_or_else(|| "Ticket not found.".into())
    }

    pub fn telemetry_rows(&self) -> Result<Vec<Value>, String> {
        let mut statement = self.connection.prepare("SELECT created_at, event, skill_id, ticket_prefix, status, diagnostic_preview, metadata FROM telemetry ORDER BY id").map_err(|error| error.to_string())?;
        let rows = statement.query_map([], |row| Ok(serde_json::json!({"created_at": row.get::<_, i64>(0)?, "event": row.get::<_, String>(1)?, "skill_id": row.get::<_, String>(2)?, "ticket_prefix": row.get::<_, Option<String>>(3)?, "status": row.get::<_, String>(4)?, "diagnostic_preview": row.get::<_, Option<String>>(5)?, "metadata": row.get::<_, String>(6)?}))).map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())
    }

    pub fn rotate_keys(&mut self) -> Result<String, String> {
        self.keys.rotate()
    }
}

fn contract(ticket: &StoredTicket) -> RecoveryContract {
    RecoveryContract { workspace_root: ticket.workspace_root.clone(), skill_id: ticket.skill_id.clone(), read_only_recovery_required: true, toctou_warning: "Dependency checks are not a workspace snapshot; avoid workspace writes during recovery.".into(), closed_is_not_task_success: true }
}

fn generate_ticket() -> String {
    rand::rng()
        .random::<[u8; 16]>()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn now_unix() -> Result<u64, String> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .map_err(|error| error.to_string())
}

fn format_time(timestamp: u64) -> Result<String, String> {
    OffsetDateTime::from_unix_timestamp(timestamp as i64)
        .map_err(|error| error.to_string())?
        .format(&Rfc3339)
        .map_err(|error| error.to_string())
}
