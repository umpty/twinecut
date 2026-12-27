#![no_main]

use libfuzzer_sys::fuzz_target;
use twinecut_core::charset;
use twinecut_core::model::RawName;
use twinecut_core::names::{self, Rules};

fuzz_target!(|data: &[u8]| {
    let mut name = RawName::unknown(data);
    name.backslash = data.len() % 2 == 0;
    let guess = charset::guess([&name], None);
    let charset = guess.map_or(charset::Charset::UTF_8, |guess| guess.best());
    let text = names::text(&name, charset);
    for rules in [Rules::Unix, Rules::Windows] {
        let Some(inside) = names::inside(&text, rules) else {
            continue;
        };
        for part in &inside.parts {
            assert!(!part.is_empty() && part != "." && part != "..");
            assert!(!part.contains(['/', '\0']));
            if rules == Rules::Windows {
                assert!(!part.contains(['\\', ':', '*', '?', '"', '<', '>', '|']));
                assert!(!part.ends_with(['.', ' ']));
            }
        }
        // What is safe stays as it is. On Unix a folder may be called like a drive.
        if rules == Rules::Windows {
            let again = names::inside(&inside.parts.join("/"), rules).unwrap();
            assert_eq!(again.parts, inside.parts);
        }
    }
    // A link that is allowed cannot get above the folder.
    if names::link_stays_inside(&text, 2, Rules::Unix) {
        let mut depth = 2_i64;
        for part in text.split('/') {
            match part {
                "" | "." => {}
                ".." => depth -= 1,
                _ => depth += 1,
            }
            assert!(depth >= 0);
        }
    }
});
