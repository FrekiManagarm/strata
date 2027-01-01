//! Saved queries: one `.sql` file each, in a `queries` folder next to
//! `connections.toml`. Plain files, so that other tools (an editor, git…) can
//! use them too: what is on disk is read again every time.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use super::{SaveOutcome, private_file};

/// Longest name, in bytes: file systems stop at 255, extension included.
const NAME_LIMIT: usize = 200;

pub struct Queries {
    dir: PathBuf,
}

impl Queries {
    /// The queries saved in `dir`, the folder of `connections.toml`.
    pub fn open(dir: &Path) -> Self {
        Self { dir: dir.join("queries") }
    }

    /// Their names, without the extension, in alphabetical order.
    pub fn list(&self) -> Vec<String> {
        let Ok(files) = fs::read_dir(&self.dir) else { return vec![] };
        let mut names: Vec<String> = files
            .flatten()
            .filter(|f| f.path().is_file())
            .filter_map(|f| f.file_name().to_str()?.strip_suffix(".sql").map(String::from))
            // One Strata couldn't write back isn't offered.
            .filter(|name| valid_name(name).is_ok_and(|n| n == *name))
            .collect();
        names.sort_by_key(|n| (n.to_lowercase(), n.clone()));
        names
    }

    pub fn read(&self, name: &str) -> Result<String> {
        let path = self.path(&valid_name(name)?);
        fs::read_to_string(&path).with_context(|| format!("“{name}” couldn't be read"))
    }

    /// Write `sql` under `name`. `was` is what the file held when it was
    /// opened: it is only replaced if it still does. Without it, `name` must
    /// be free.
    pub fn save(&self, name: &str, sql: &str, was: Option<&str>) -> Result<SaveOutcome> {
        let name = valid_name(name)?;
        let path = self.path(&name);
        match (was, fs::read(&path)) {
            (None, _) if path.exists() => bail!("There is already a query named “{name}”."),
            (Some(was), Ok(now)) if now != was.as_bytes() => return Ok(SaveOutcome::ChangedOnDisk),
            _ => {}
        }
        private_file::write(&path, sql)?;
        Ok(SaveOutcome::Saved(name))
    }

    /// Returns the name it now has.
    pub fn rename(&self, from: &str, to: &str) -> Result<String> {
        let to = valid_name(to)?;
        let (old, new) = (self.path(&valid_name(from)?), self.path(&to));
        // Changing only the case finds the file itself on macOS.
        let itself = || fs::canonicalize(&old).ok() == fs::canonicalize(&new).ok();
        if new.exists() && !itself() {
            bail!("There is already a query named “{to}”.");
        }
        fs::rename(&old, &new).with_context(|| format!("“{from}” couldn't be renamed"))?;
        Ok(to)
    }

    pub fn delete(&self, name: &str) -> Result<()> {
        match fs::remove_file(self.path(&valid_name(name)?)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e).with_context(|| format!("“{name}” couldn't be deleted")),
            _ => Ok(()),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.sql"))
    }
}

/// `name` as a file name, spaces around it and `.sql` left out. Nothing that
/// leaves the folder, hides the file, or that another system can't hold.
pub fn valid_name(name: &str) -> Result<String> {
    let name = name.trim();
    let name = name.strip_suffix(".sql").unwrap_or(name).trim_end();
    if name.is_empty() {
        bail!("Give the query a name.");
    }
    if name.len() > NAME_LIMIT {
        bail!("This name is too long.");
    }
    if name.starts_with('.') {
        bail!("A name can't start with a dot.");
    }
    if let Some(c) = name.chars().find(|c| c.is_control() || r#"/\:*?"<>|"#.contains(*c)) {
        bail!("A name can't contain {}.", if c.is_control() { "line breaks or tabs".to_string() } else { format!("“{c}”") });
    }
    Ok(name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queries(tag: &str) -> (Queries, PathBuf) {
        let dir = std::env::temp_dir().join(format!("strata-queries-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        (Queries::open(&dir), dir)
    }

    fn saved(name: &str) -> SaveOutcome {
        SaveOutcome::Saved(name.into())
    }

    #[test]
    fn queries_are_plain_files() {
        let (q, dir) = queries("files");
        assert!(q.list().is_empty(), "no folder yet");
        assert_eq!(q.save(" mrr by month.sql ", "SELECT 1;\n", None).unwrap(), saved("mrr by month"));
        q.save("Élan v1.2", "SELECT 2", None).unwrap();
        assert_eq!(fs::read_to_string(dir.join("queries/mrr by month.sql")).unwrap(), "SELECT 1;\n");

        // Files put there by something else count; the rest is ignored.
        fs::write(dir.join("queries/Active.sql"), "SELECT 3").unwrap();
        fs::write(dir.join("queries/notes.txt"), "").unwrap();
        fs::write(dir.join("queries/.hidden.sql"), "").unwrap();
        fs::create_dir(dir.join("queries/folder.sql")).unwrap();
        assert_eq!(q.list(), ["Active", "mrr by month", "Élan v1.2"]);
        assert_eq!(q.read("Active").unwrap(), "SELECT 3");

        q.delete("Active").unwrap();
        q.delete("Active").unwrap();
        assert!(q.read("Active").is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.join("queries/mrr by month.sql")).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn nothing_is_overwritten_unseen() {
        let (q, dir) = queries("overwrite");
        q.save("a", "one", None).unwrap();
        assert!(q.save("a", "two", None).unwrap_err().to_string().contains("already"));
        assert_eq!(q.save("a", "two", Some("one")).unwrap(), saved("a"));

        fs::write(dir.join("queries/a.sql"), "from elsewhere").unwrap();
        assert_eq!(q.save("a", "three", Some("two")).unwrap(), SaveOutcome::ChangedOnDisk);
        assert_eq!(q.read("a").unwrap(), "from elsewhere");
        // Deleted meanwhile: saving brings it back.
        q.delete("a").unwrap();
        q.save("a", "three", Some("two")).unwrap();

        q.save("b", "other", None).unwrap();
        assert!(q.rename("a", "b").is_err());
        assert_eq!((q.read("a").unwrap(), q.read("b").unwrap()), ("three".into(), "other".into()));
        assert_eq!(q.rename("a", "A").unwrap(), "A");
        assert_eq!(q.rename("A", "c.sql").unwrap(), "c");
        assert_eq!(q.list(), ["b", "c"]);
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn names_stay_in_the_folder() {
        for name in ["", "  ", ".sql", "..", "../connections", "a/b", r"a\b", ".hidden", "a\nb", "a:b", "what?", &"x".repeat(300)] {
            assert!(valid_name(name).is_err(), "{name:?}");
        }
        assert_eq!(valid_name(" a.b.sql ").unwrap(), "a.b");
    }
}
