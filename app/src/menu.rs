//! The entry in the menu of Explorer. Windows reads it from the registry, and twinecut only writes
//! there when somebody switches it on.

/// Whether the entry is there. `None` on systems where this is not a choice of the user.
#[cfg(not(windows))]
pub(crate) fn is_on() -> Option<bool> {
    None
}

#[cfg(not(windows))]
pub(crate) fn switch(_: bool) -> Result<(), String> {
    Err("this system has no such menu".to_owned())
}

#[cfg(windows)]
pub(crate) use explorer::{is_on, switch};

#[cfg(windows)]
mod explorer {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    /// Files, and folders.
    const PLACES: [&str; 2] = [
        r"HKCU\Software\Classes\*\shell\twinecut",
        r"HKCU\Software\Classes\Directory\shell\twinecut",
    ];
    const NAME: &str = "Pack with twinecut";
    const WITHOUT_WINDOW: u32 = 0x0800_0000;

    /// Runs the program of Windows for the registry.
    fn registry(arguments: &[&str]) -> Result<(), String> {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        let program = std::path::Path::new(&root).join(r"System32\reg.exe");
        let output = Command::new(program)
            .args(arguments)
            .creation_flags(WITHOUT_WINDOW)
            .output()
            .map_err(|error| error.to_string())?;
        if output.status.success() {
            return Ok(());
        }
        let why = String::from_utf8_lossy(&output.stderr);
        Err(why.trim().to_owned())
    }

    #[expect(clippy::unnecessary_wraps, reason = "other systems have no such menu")]
    pub(crate) fn is_on() -> Option<bool> {
        Some(
            PLACES
                .iter()
                .all(|place| registry(&["query", place]).is_ok()),
        )
    }

    pub(crate) fn switch(on: bool) -> Result<(), String> {
        let program = std::env::current_exe().map_err(|error| error.to_string())?;
        let program = program.display().to_string();
        let command = format!("\"{program}\" --pack \"%1\"");
        for place in PLACES {
            if !on {
                if registry(&["query", place]).is_ok() {
                    registry(&["delete", place, "/f"])?;
                }
                continue;
            }
            let line = format!(r"{place}\command");
            registry(&["add", place, "/ve", "/d", NAME, "/f"])?;
            registry(&["add", place, "/v", "Icon", "/d", &program, "/f"])?;
            registry(&["add", &line, "/ve", "/d", &command, "/f"])?;
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn comes_and_goes() {
            if std::env::var_os("GITHUB_ACTIONS").is_none() {
                // The menu belongs to whoever sits at this computer.
                return;
            }
            assert_eq!(is_on(), Some(false));
            switch(true).unwrap();
            assert_eq!(is_on(), Some(true));
            switch(true).unwrap();
            switch(false).unwrap();
            assert_eq!(is_on(), Some(false));
            switch(false).unwrap();
        }
    }
}
