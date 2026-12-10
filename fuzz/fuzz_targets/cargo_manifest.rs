#![no_main]

use libfuzzer_sys::fuzz_target;
use tracejit_vm::fuzzing::parse_cargo_manifest;

fuzz_target!(|data: &[u8]| {
    parse_cargo_manifest(data);
});
