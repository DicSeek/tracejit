use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use hmac::{Hmac, Mac};
use regex::{Captures, Regex};
use sha2::Sha256;
use tracejit_core::{keyring, private_fs};
use zeroize::Zeroizing;

const FINGERPRINT_PURPOSE: &[u8] = b"tracejit/fingerprint-hmac/v1";

pub struct Keyring {
    keys: keyring::Keyring,
    active: (String, Zeroizing<[u8; 32]>),
}

impl Keyring {
    pub fn load_or_create(directory: &Path) -> Result<Self, String> {
        let keys = keyring::Keyring::load_or_create(directory)?;
        let id = keys.active_id()?;
        let key = keys.derive_key(&id, FINGERPRINT_PURPOSE)?;
        Ok(Self {
            keys,
            active: (id, key),
        })
    }

    pub fn key_id(&self) -> &str {
        &self.active.0
    }

    pub fn hmac(&self, value: &str) -> String {
        digest(self.active.1.as_ref(), value)
    }

    pub fn key(&self, key_id: &str) -> Result<[u8; 32], String> {
        self.fingerprint_key(key_id).map(|key| *key)
    }

    pub fn hmac_with_key(&self, key_id: &str, value: &str) -> Result<String, String> {
        let key = self.fingerprint_key(key_id)?;
        Ok(digest(key.as_ref(), value))
    }

    pub fn rotate(&mut self) -> Result<String, String> {
        let id = self.keys.rotate()?;
        let key = self.keys.derive_key(&id, FINGERPRINT_PURPOSE)?;
        self.active = (id.clone(), key);
        Ok(id)
    }

    fn fingerprint_key(&self, id: &str) -> Result<Zeroizing<[u8; 32]>, String> {
        if id == self.key_id() {
            return Ok(self.active.1.clone());
        }
        self.keys.derive_key(id, FINGERPRINT_PURPOSE)
    }
}

fn digest(key: &[u8], value: &str) -> String {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC accepts a 32-byte key");
    mac.update(value.as_bytes());
    hex(&mac.finalize().into_bytes())
}

pub fn protect_directory(path: &Path) -> Result<(), String> {
    private_fs::protect_path(path).map_err(|error| error.to_string())?;
    for entry in fs::read_dir(path).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let kind = entry.file_type().map_err(|error| error.to_string())?;
        if kind.is_dir() {
            protect_directory(&entry.path())?;
        } else if kind.is_file() {
            // SQLite sidecars and temporary files may disappear during the walk.
            match private_fs::protect_path(&entry.path()) {
                Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.to_string()),
                _ => {}
            }
        }
    }
    Ok(())
}

pub fn redact(text: &str) -> String {
    let assignment = Regex::new(r#"(?i)(password|passwd|secret|token|api[_-]?key|authorization|private[_-]?key)(\s*[:=]\s*)(["']?)[^,\s;"']+"#).expect("valid redaction regex");
    let text = assignment.replace_all(text, |captures: &Captures| {
        format!("{}{}{}<redacted>", &captures[1], &captures[2], &captures[3])
    });
    let bearer = Regex::new(r"(?i)bearer\s+[A-Za-z0-9._~+/=-]+").expect("valid bearer regex");
    bearer.replace_all(&text, "Bearer <redacted>").into_owned()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_preserves_historical_hmacs() {
        let directory = tempfile::tempdir().unwrap();
        let mut keys = Keyring::load_or_create(directory.path()).unwrap();
        let sample = "fingerprint";
        let mut history = vec![(keys.key_id().to_owned(), keys.hmac(sample))];
        for _ in 0..2 {
            let id = keys.rotate().unwrap();
            assert_eq!(keys.key_id(), id);
            assert_eq!(
                fs::read_to_string(directory.path().join("active")).unwrap(),
                id
            );
            assert!(history.iter().all(|(previous, _)| previous != &id));
            history.push((id, keys.hmac(sample)));
        }

        drop(keys);
        let keys = Keyring::load_or_create(directory.path()).unwrap();
        assert_eq!(keys.key_id(), history.last().unwrap().0);
        for (id, hmac) in history {
            assert!(directory.path().join(format!("{id}.key")).is_file());
            assert_eq!(keys.hmac_with_key(&id, sample).unwrap(), hmac);
        }
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 4);
    }

    #[test]
    fn failed_rotation_cleans_unpublished_files() {
        let directory = tempfile::tempdir().unwrap();
        let mut keys = Keyring::load_or_create(directory.path()).unwrap();
        let original = keys.key_id().to_owned();
        let active = directory.path().join("active");
        let saved = directory.path().join("saved");
        fs::rename(&active, &saved).unwrap();
        fs::create_dir(&active).unwrap();

        assert!(
            keys.rotate()
                .unwrap_err()
                .contains("Cannot publish active key")
        );
        assert_eq!(keys.key_id(), original);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 3);
        assert!(directory.path().join(format!("{original}.key")).is_file());

        fs::remove_dir(&active).unwrap();
        fs::rename(saved, &active).unwrap();
        let id = keys.rotate().unwrap();
        assert_ne!(id, original);
        assert_eq!(fs::read_to_string(active).unwrap(), id);
    }
}
