use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use hkdf::Hkdf;
use rand::Rng;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::private_fs::{create_directory, write_private_atomic, write_private_new};

pub struct Keyring {
    directory: PathBuf,
}

impl Keyring {
    pub fn load_or_create(directory: &Path) -> Result<Self, String> {
        create_directory(directory)
            .map_err(|error| format!("Cannot protect key directory: {error}"))?;
        let keys = Self {
            directory: directory.into(),
        };
        match keys.read_active_id() {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                keys.publish_new_key(false)?;
            }
            Err(error) => return Err(format!("Cannot read active key id: {error}")),
        }
        Ok(keys)
    }

    pub fn active_id(&self) -> Result<String, String> {
        self.read_active_id()
            .map_err(|error| format!("Cannot read active key id: {error}"))
    }

    pub fn derive_key(&self, id: &str, purpose: &[u8]) -> Result<Zeroizing<[u8; 32]>, String> {
        if !valid_key_id(id) {
            return Err("Invalid key id.".into());
        }
        let path = self.directory.join(format!("{id}.key"));
        let mut master = Zeroizing::new([0; 32]);
        let mut file = open_regular_file(&path)
            .map_err(|error| format!("Key {id} is unavailable: {error}"))?;
        file.read_exact(master.as_mut())
            .map_err(|error| format!("Cannot read key {id}: {error}"))?;
        if file.read(&mut [0]).map_err(|error| error.to_string())? != 0 {
            return Err("Master key must contain exactly 32 bytes.".into());
        }
        let mut derived = Zeroizing::new([0; 32]);
        Hkdf::<Sha256>::new(None, master.as_ref())
            .expand(purpose, derived.as_mut())
            .map_err(|_| "Key derivation failed.".to_string())?;
        Ok(derived)
    }

    pub fn rotate(&self) -> Result<String, String> {
        self.publish_new_key(true)
    }

    fn read_active_id(&self) -> io::Result<String> {
        let mut id = String::new();
        open_regular_file(&self.directory.join("active"))?.read_to_string(&mut id)?;
        let id = id.trim();
        if !valid_key_id(id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The active key id is malformed.",
            ));
        }
        Ok(id.to_owned())
    }

    fn publish_new_key(&self, replace: bool) -> Result<String, String> {
        let id = format!("{:032x}", rand::rng().random::<u128>());
        let key_path = self.directory.join(format!("{id}.key"));
        let master = Zeroizing::new(rand::rng().random::<[u8; 32]>());
        write_private_new(&key_path, master.as_ref())
            .map_err(|error| format!("Cannot store private key: {error}"))?;
        match write_private_atomic(&self.directory.join("active"), id.as_bytes(), replace) {
            Ok(()) => Ok(id),
            Err(error) => {
                // A concurrent initializer published its fully written key first.
                if !replace && let Ok(active) = self.active_id() {
                    if active != id {
                        let _ = fs::remove_file(&key_path);
                    }
                    return Ok(active);
                }
                let _ = fs::remove_file(&key_path);
                Err(format!("Cannot publish active key: {error}"))
            }
        }
    }
}

fn valid_key_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn open_regular_file(path: &Path) -> io::Result<File> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Expected a regular key file.",
        ));
    }
    File::open(path)
}
