//! What the user chose, kept between runs.

use std::fs;
use std::io;
use std::path::Path;

use crate::jobs::Choices;

const NAME: &str = "choices.json";

/// Reads the choices. A file that is missing or damaged gives the defaults.
pub(crate) fn load(folder: &Path) -> Choices {
    fs::read(folder.join(NAME))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Writes them in one step, so that a crash leaves the old or the new ones.
pub(crate) fn save(folder: &Path, choices: &Choices) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    let new = folder.join(format!("{NAME}.new"));
    fs::write(&new, serde_json::to_vec_pretty(choices)?)?;
    fs::rename(new, folder.join(NAME))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_survive_and_damage_gives_the_defaults() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().join("new");
        assert_eq!(load(&folder), Choices::default());
        let choices = Choices {
            trash: true,
            ..Choices::default()
        };
        save(&folder, &choices).unwrap();
        assert_eq!(load(&folder), choices);
        fs::write(folder.join(NAME), "{\"trash\": 7").unwrap();
        assert_eq!(load(&folder), Choices::default());
        // A newer version may know more, and an older one less.
        fs::write(folder.join(NAME), "{\"trash\": true, \"later\": 1}").unwrap();
        assert_eq!(load(&folder), choices);
    }
}
