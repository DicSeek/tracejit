use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use rand::Rng;
use serde::{Deserialize, Serialize};
use tracejit_core::{keyring::Keyring, private_fs};
use zeroize::Zeroizing;

use crate::{Trace, TraceStoreConfig, TraceSummary};

const TRACE_PURPOSE: &[u8] = b"tracejit/trace-vault-aead/v1";

enum VaultKeys {
    Persistent(Keyring),
    Session(Zeroizing<[u8; 32]>),
}

pub struct TraceVault {
    directory: PathBuf,
    keys: VaultKeys,
    ttl: Duration,
}

#[derive(Debug, Default)]
pub struct TraceListing {
    pub traces: Vec<TraceSummary>,
    pub skipped: usize,
    pub expiry_cleanup_failures: usize,
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    version: u8,
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key_id: Option<String>,
    expires_at_unix: u64,
    nonce: String,
    ciphertext: String,
}

impl Envelope {
    fn associated_data(&self) -> String {
        let id = &self.id;
        let expiry = self.expires_at_unix;
        match &self.key_id {
            Some(key_id) => format!("tracejit.trace.v2:{id}:{expiry}:{key_id}"),
            None => format!("tracejit.trace.v1:{id}:{expiry}"),
        }
    }
}

impl TraceVault {
    pub fn open(directory: &Path) -> Result<Self, String> {
        Self::open_with_ttl(directory, TraceStoreConfig::default().ttl)
    }

    pub fn open_with_ttl(directory: &Path, ttl: Duration) -> Result<Self, String> {
        Self::open_with_keyring(directory, &directory.join("keys"), ttl)
    }

    pub fn open_with_keyring(
        directory: &Path,
        key_directory: &Path,
        ttl: Duration,
    ) -> Result<Self, String> {
        if !key_directory.is_absolute() {
            return Err("Trace key directory must be absolute.".into());
        }
        prepare_directory(directory, ttl)?;
        Ok(Self {
            directory: directory.into(),
            keys: VaultKeys::Persistent(Keyring::load_or_create(key_directory)?),
            ttl,
        })
    }

    pub fn open_ephemeral(directory: &Path, ttl: Duration) -> Result<Self, String> {
        Self::open_with_key(directory, ttl, rand::rng().random())
    }

    pub fn open_with_key(directory: &Path, ttl: Duration, key: [u8; 32]) -> Result<Self, String> {
        let key = Zeroizing::new(key);
        prepare_directory(directory, ttl)?;
        Ok(Self {
            directory: directory.into(),
            keys: VaultKeys::Session(key),
            ttl,
        })
    }

    pub fn insert(&self, trace: &Trace) -> Result<TraceSummary, String> {
        let timestamp = now()?;
        self.purge_expired(timestamp)?;
        self.insert_with_expiry(trace, timestamp.saturating_add(self.ttl.as_secs()))
    }

    fn insert_with_expiry(
        &self,
        trace: &Trace,
        expires_at_unix: u64,
    ) -> Result<TraceSummary, String> {
        let trace = crate::redact_trace(trace.clone());
        crate::validate_trace(&trace)?;
        let nonce = rand::rng().random::<[u8; 12]>();
        let (key_id, key) = match &self.keys {
            VaultKeys::Persistent(keys) => {
                let id = keys.active_id()?;
                let key = keys.derive_key(&id, TRACE_PURPOSE)?;
                (Some(id), key)
            }
            VaultKeys::Session(key) => (None, key.clone()),
        };
        let mut envelope = Envelope {
            version: if key_id.is_some() { 2 } else { 1 },
            id: format!("{:032x}", rand::rng().random::<u128>()),
            key_id,
            expires_at_unix,
            nonce: hex(&nonce),
            ciphertext: String::new(),
        };
        let plaintext =
            Zeroizing::new(serde_json::to_vec(&trace).map_err(|error| error.to_string())?);
        let ciphertext = Aes256Gcm::new_from_slice(key.as_ref())
            .map_err(|error| error.to_string())?
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &plaintext,
                    aad: envelope.associated_data().as_bytes(),
                },
            )
            .map_err(|_| "Trace encryption failed.".to_string())?;
        envelope.ciphertext = hex(&ciphertext);
        let path = self.directory.join(format!("{}.json", envelope.id));
        private_fs::write_private_new(
            &path,
            &serde_json::to_vec_pretty(&envelope).map_err(|error| error.to_string())?,
        )
        .map_err(|error| format!("Cannot write encrypted trace: {error}"))?;
        Ok(summary(envelope, trace))
    }

    pub fn get(&self, id: &str) -> Result<Trace, String> {
        if !valid_id(id) {
            return Err("Invalid trace id.".into());
        }
        let path = self.directory.join(format!("{id}.json"));
        let envelope = read_envelope(&path)?;
        if envelope.expires_at_unix <= now()? {
            let _ = remove_file(&path);
            return Err("Trace is expired.".into());
        }
        self.decrypt(&envelope)
    }

    pub fn list(&self) -> Result<Vec<TraceSummary>, String> {
        Ok(self.list_with_diagnostics()?.traces)
    }

    pub fn list_with_diagnostics(&self) -> Result<TraceListing, String> {
        let timestamp = now()?;
        let mut listing = TraceListing::default();
        for path in self.envelope_paths()? {
            let Ok(path) = path else {
                listing.skipped += 1;
                continue;
            };
            let Ok(envelope) = read_envelope(&path) else {
                listing.skipped += 1;
                continue;
            };
            if envelope.expires_at_unix <= timestamp {
                if remove_file(&path).is_err() {
                    listing.expiry_cleanup_failures += 1;
                }
                continue;
            }
            match self.decrypt(&envelope) {
                Ok(trace) => listing.traces.push(summary(envelope, trace)),
                Err(_) => listing.skipped += 1,
            }
        }
        listing
            .traces
            .sort_by(|left, right| left.trace_id.cmp(&right.trace_id));
        Ok(listing)
    }

    pub fn remove(&self, id: &str) -> Result<(), String> {
        if !valid_id(id) {
            return Err("Invalid trace id.".into());
        }
        remove_file(&self.directory.join(format!("{id}.json")))
            .map_err(|error| format!("Cannot remove trace: {error}"))
    }

    fn decrypt(&self, envelope: &Envelope) -> Result<Trace, String> {
        let key = match (&self.keys, envelope.key_id.as_deref()) {
            (VaultKeys::Persistent(keys), Some(id)) => keys.derive_key(id, TRACE_PURPOSE)?,
            (VaultKeys::Session(key), None) => key.clone(),
            _ => return Err("Trace encryption key is unavailable in this vault.".into()),
        };
        let nonce = unhex(&envelope.nonce)?;
        let ciphertext = unhex(&envelope.ciphertext)?;
        if nonce.len() != 12 {
            return Err("Invalid AEAD nonce.".into());
        }
        let plaintext = Zeroizing::new(
            Aes256Gcm::new_from_slice(key.as_ref())
                .map_err(|error| error.to_string())?
                .decrypt(
                    Nonce::from_slice(&nonce),
                    Payload {
                        msg: &ciphertext,
                        aad: envelope.associated_data().as_bytes(),
                    },
                )
                .map_err(|_| {
                    "Trace authentication failed; refusing to use modified data.".to_string()
                })?,
        );
        let trace = serde_json::from_slice(&plaintext)
            .map_err(|error| format!("Invalid encrypted trace: {error}"))?;
        crate::validate_trace(&trace)?;
        Ok(trace)
    }

    fn purge_expired(&self, timestamp: u64) -> Result<(), String> {
        for path in self.envelope_paths()?.flatten() {
            if let Ok(envelope) = read_envelope(&path)
                && envelope.expires_at_unix <= timestamp
            {
                let _ = remove_file(&path);
            }
        }
        Ok(())
    }

    fn envelope_paths(&self) -> Result<impl Iterator<Item = io::Result<PathBuf>>, String> {
        Ok(fs::read_dir(&self.directory)
            .map_err(|error| format!("Cannot list trace storage: {error}"))?
            .map(|entry| entry.map(|entry| entry.path()))
            .filter(|entry| match entry {
                Ok(path) => path
                    .extension()
                    .is_some_and(|extension| extension == "json"),
                Err(_) => true,
            }))
    }
}

fn prepare_directory(directory: &Path, ttl: Duration) -> Result<(), String> {
    if ttl.as_secs() == 0 || ttl > Duration::from_secs(24 * 60 * 60) {
        return Err("Trace TTL must be between one second and 24 hours.".into());
    }
    if !directory.is_absolute() {
        return Err("Trace storage directory must be absolute.".into());
    }
    private_fs::create_directory(directory)
        .map_err(|error| format!("Cannot protect trace storage: {error}"))
}

fn read_envelope(path: &Path) -> Result<Envelope, String> {
    let id = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|id| valid_id(id))
        .ok_or_else(|| "Invalid trace filename.".to_string())?;
    let bytes = fs::symlink_metadata(path)
        .and_then(|metadata| {
            if metadata.is_file() {
                fs::read(path)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Expected a regular trace file.",
                ))
            }
        })
        .map_err(|error| format!("Cannot read trace envelope: {error}"))?;
    let envelope: Envelope = serde_json::from_slice(&bytes)
        .map_err(|error| format!("Invalid trace envelope: {error}"))?;
    let valid_version = match (envelope.version, envelope.key_id.as_deref()) {
        (1, None) => true,
        (2, Some(key_id)) => valid_id(key_id),
        _ => false,
    };
    if !valid_version || envelope.id != id {
        return Err("Invalid trace envelope metadata.".into());
    }
    Ok(envelope)
}

fn summary(envelope: Envelope, trace: Trace) -> TraceSummary {
    TraceSummary {
        trace_id: envelope.id,
        task_family: trace.task_family,
        events: trace.events.len(),
        outcome: trace.outcome,
        expires_at_unix: envelope.expires_at_unix,
    }
}

fn remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn now() -> Result<u64, String> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())
        .map(|duration| duration.as_secs())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Result<Vec<u8>, String> {
    if !text.len().is_multiple_of(2) || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("Invalid hexadecimal encoding.".into());
    }
    (0..text.len())
        .step_by(2)
        .map(|offset| {
            u8::from_str_radix(&text[offset..offset + 2], 16).map_err(|error| error.to_string())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::{TRACE_SCHEMA_VERSION, TraceOutcome};

    fn trace() -> Trace {
        Trace {
            schema_version: TRACE_SCHEMA_VERSION,
            task_family: "repo_ci_compliance".into(),
            host: "codex_cli".into(),
            params: json!({}),
            events: Vec::new(),
            final_output: Value::Null,
            outcome: TraceOutcome::Success,
        }
    }

    #[test]
    fn persistent_vault_reopens_and_decrypts_all_key_generations() {
        let directory = tempfile::tempdir().unwrap();
        let vault = TraceVault::open(directory.path()).unwrap();
        let key_directory = directory.path().join("keys");
        let keys = Keyring::load_or_create(&key_directory).unwrap();
        let trace = trace();
        let mut stored = Vec::new();
        let mut id = keys.active_id().unwrap();
        for generation in 0..3 {
            if generation != 0 {
                id = keys.rotate().unwrap();
            }
            let entry = vault.insert(&trace).unwrap();
            let envelope =
                read_envelope(&directory.path().join(format!("{}.json", entry.trace_id))).unwrap();
            assert_eq!(envelope.key_id.as_deref(), Some(id.as_str()));
            stored.push(entry);
        }
        drop(vault);

        let vault = TraceVault::open(directory.path()).unwrap();
        assert_eq!(keys.active_id().unwrap(), id);
        for entry in &stored {
            assert_eq!(vault.get(&entry.trace_id).unwrap(), trace);
        }
        stored.sort_by(|left, right| left.trace_id.cmp(&right.trace_id));
        assert_eq!(vault.list().unwrap(), stored);
    }

    #[test]
    fn listing_expires_and_skips_bad_envelopes() {
        let directory = tempfile::tempdir().unwrap();
        let vault = TraceVault::open(directory.path()).unwrap();
        let trace = trace();
        let valid = vault.insert(&trace).unwrap();
        let valid_second = vault.insert(&trace).unwrap();
        let expired = vault.insert_with_expiry(&trace, 1).unwrap();
        let expired_path = directory.path().join(format!("{}.json", expired.trace_id));
        let malformed_path = directory.path().join(format!("{:032x}.json", 0));
        fs::write(&malformed_path, b"{not json").unwrap();

        let tampered = vault
            .insert_with_expiry(&trace, valid.expires_at_unix)
            .unwrap();
        let tampered_path = directory.path().join(format!("{}.json", tampered.trace_id));
        let mut envelope = read_envelope(&tampered_path).unwrap();
        envelope.nonce = "xéx".into();
        fs::write(&tampered_path, serde_json::to_vec(&envelope).unwrap()).unwrap();
        let foreign = TraceVault::open_ephemeral(directory.path(), Duration::from_secs(900))
            .unwrap()
            .insert_with_expiry(&trace, valid.expires_at_unix)
            .unwrap();
        assert!(vault.get(&foreign.trace_id).is_err());

        let listing = vault.list_with_diagnostics().unwrap();
        let mut expected = vec![valid, valid_second];
        expected.sort_by(|left, right| left.trace_id.cmp(&right.trace_id));
        assert_eq!(listing.traces, expected);
        assert_eq!(listing.skipped, 3);
        assert_eq!(listing.expiry_cleanup_failures, 0);
        assert!(!expired_path.exists());
        assert!(malformed_path.is_file());
        assert!(tampered_path.is_file());
    }

    #[test]
    fn explicit_session_keys_control_reopens() {
        let directory = tempfile::tempdir().unwrap();
        let ttl = TraceStoreConfig::default().ttl;
        let trace = trace();
        let vault = TraceVault::open_with_key(directory.path(), ttl, [3; 32]).unwrap();
        let entry = vault.insert(&trace).unwrap();
        drop(vault);
        let same_key = TraceVault::open_with_key(directory.path(), ttl, [3; 32]).unwrap();
        assert_eq!(same_key.get(&entry.trace_id).unwrap(), trace);
        let other_key = TraceVault::open_with_key(directory.path(), ttl, [4; 32]).unwrap();
        assert!(
            other_key
                .get(&entry.trace_id)
                .unwrap_err()
                .contains("authentication")
        );
        assert!(!directory.path().join("keys").exists());
    }
}
