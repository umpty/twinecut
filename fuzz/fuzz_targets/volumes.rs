#![no_main]

mod host;

use libfuzzer_sys::fuzz_target;
use twinecut_core::model::Joint;

fuzz_target!(|data: &[u8]| {
    let half = data.len() / 2;
    let parts = vec![data[..half].to_vec(), data[half..].to_vec()];
    host::run(parts.clone(), Joint::Volumes);
    host::run(parts, Joint::Cut);
});
