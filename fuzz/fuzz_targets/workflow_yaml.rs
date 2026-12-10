#![no_main]

use libfuzzer_sys::fuzz_target;
use tracejit_vm::fuzzing::parse_workflow;

fuzz_target!(|data: &[u8]| {
    parse_workflow(data);
});
