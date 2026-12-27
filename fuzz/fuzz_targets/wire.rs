#![no_main]

use libfuzzer_sys::fuzz_target;
use twinecut_core::wire::{self, Report};

fuzz_target!(|data: &[u8]| {
    let mut rest = data;
    while let Ok(Some(report)) = wire::receive_report(&mut rest) {
        // No message is sent for no content.
        if report == Report::Data(Vec::new()) {
            continue;
        }
        let mut bytes = Vec::new();
        wire::send_report(&mut bytes, &report).unwrap();
        assert_eq!(
            wire::receive_report(&mut bytes.as_slice()).unwrap(),
            Some(report)
        );
    }
    drop(wire::receive_command(&mut &data[..]));
});
