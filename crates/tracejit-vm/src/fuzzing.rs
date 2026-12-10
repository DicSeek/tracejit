//! Byte-oriented entry points for the native parsers.

use crate::{cargo, ci, reader::MAX_FILE_BYTES};

/// Return whether the native Cargo manifest decoder accepts these bytes.
pub fn parse_cargo_manifest(bytes: &[u8]) -> bool {
    bounded_text(bytes).is_some_and(|text| cargo::parse_manifest(text).is_ok())
}

/// Return whether the native GitHub Actions workflow parser accepts these bytes.
pub fn parse_workflow(bytes: &[u8]) -> bool {
    bounded_text(bytes).is_some_and(|text| ci::parse_workflow(text).is_ok())
}

fn bounded_text(bytes: &[u8]) -> Option<&str> {
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return None;
    }
    std::str::from_utf8(bytes).ok()
}
