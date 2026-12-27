#![no_main]

mod host;

use libfuzzer_sys::fuzz_target;
use twinecut_core::model::Joint;

fuzz_target!(|data: &[u8]| host::run(vec![data.to_vec()], Joint::Cut));
