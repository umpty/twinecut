//! A folder to work in, and the program to run in it.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub(crate) struct Desk {
    folder: tempfile::TempDir,
}

pub(crate) struct Answer {
    pub(crate) code: i32,
    pub(crate) out: String,
    pub(crate) err: String,
}

impl Desk {
    pub(crate) fn new() -> Self {
        Self {
            folder: tempfile::tempdir().expect("the desk works"),
        }
    }

    pub(crate) fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    pub(crate) fn put(&self, name: &str, data: &[u8]) -> PathBuf {
        let path = self.path(name);
        fs::write(&path, data).expect("the desk works");
        path
    }

    /// Puts an archive on the desk that a real program made. See compare/make.sh.
    pub(crate) fn real(&self, name: &str) -> PathBuf {
        let from = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/archives")
            .join(name);
        self.put(name, &fs::read(from).expect("the desk works"))
    }

    pub(crate) fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_twinecut"));
        command
            .current_dir(self.folder.path())
            .env_remove("TWINECUT_PASSWORD")
            .env("LC_ALL", "C")
            .env("TZ", "UTC")
            .stdin(Stdio::null());
        command
    }

    pub(crate) fn run(&self, arguments: &[impl AsRef<OsStr>]) -> Answer {
        answer(self.command().args(arguments))
    }

    pub(crate) fn unpack(&self, archive: &str) -> Answer {
        self.run(&["unpack", archive])
    }

    /// Everything on the desk except the archives themselves: files with their content, links with
    /// their target, and folders.
    pub(crate) fn state(&self) -> BTreeMap<String, String> {
        let mut found = BTreeMap::new();
        look(self.folder.path(), self.folder.path(), &mut found);
        found
    }

    pub(crate) fn names(&self) -> Vec<String> {
        self.state().into_keys().collect()
    }
}

fn look(root: &Path, folder: &Path, found: &mut BTreeMap<String, String>) {
    for entry in fs::read_dir(folder).expect("the desk works") {
        let path = entry.expect("the desk works").path();
        let name = path.strip_prefix(root).expect("the desk works");
        let name = name.to_str().expect("the desk works").replace('\\', "/");
        if path.is_symlink() {
            let target = fs::read_link(&path).expect("the desk works");
            let target = target.to_str().expect("the desk works").replace('\\', "/");
            found.insert(name, format!("-> {target}"));
        } else if path.is_dir() {
            found.insert(format!("{name}/"), String::new());
            look(root, &path, found);
        } else {
            let content = fs::read(&path).expect("the desk works");
            found.insert(name, String::from_utf8_lossy(&content).into_owned());
        }
    }
}

pub(crate) fn answer(command: &mut Command) -> Answer {
    let output = command.output().expect("the desk works");
    Answer {
        code: output.status.code().unwrap_or(-1),
        out: String::from_utf8(output.stdout).expect("the desk works"),
        err: String::from_utf8(output.stderr).expect("the desk works"),
    }
}
