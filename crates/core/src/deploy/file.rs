use std::path::PathBuf;
use anyhow::anyhow;
use anyhow_ext::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_with::serde_as;
use smartstring::alias::String;

#[serde_as]
#[derive(Debug, Clone, Eq, PartialEq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct File {
    name: String,
}

impl From<String> for File {
    fn from(name: String) -> Self {
        Self { name }
    }
}

impl TryFrom<&PathBuf> for File {
    type Error = anyhow_ext::Error;

    fn try_from(path: &PathBuf) -> Result<Self> {
        if !path.exists() || path.is_dir() {
            Err(anyhow!("{:?} is not a valid file", path))
        }
        else {
            Ok(Self {
                name: path.file_name()
                    .ok_or(anyhow!("File name is empty"))?
                    .to_string_lossy()
                    .into()
            })
        }
    }
}

impl File {
    #[inline(always)]
    pub fn name(&self) -> &str {
        self.name.as_str()
    }

    pub fn should_move(&self, from: &PathBuf, to: &PathBuf) -> Result<bool> {
        let old = from.join(self.name.as_str());
        let new = to.join(self.name.as_str());
        if !old.exists() {
            Ok(false)
        }
        else if !new.exists() {
            Ok(true)
        }
        else if old.metadata()?.modified()? != new.metadata()?.modified()? {
            Ok(true)
        }

        else {
            Ok(false)
        }
    }

    #[inline(always)]
    pub fn should_delete(&self, from: &PathBuf, based_on: &PathBuf) -> Result<bool> {
        Ok(from.join(self.name.as_str()).exists() && !based_on.join(self.name.as_str()).exists())
    }

    pub fn copy(&self, from: &PathBuf, to: &PathBuf) -> Result<()> {
        let old = from.join(self.name.as_str());
        let new = to.join(self.name.as_str());
        if old.exists() {
            // The file there can be a hard link, left by the hard link method or made by the
            // player: written into, it would change every other name it has, the storage's too.
            if new.symlink_metadata().is_ok() {
                std::fs::remove_file(&new)?;
            }
            std::fs::copy(&old, &new)
                .with_context(|| format!("Failed to deploy {} to {}", self.name, &new.display()))?;
            std::fs::File::options()
                .write(true)
                .open(new)?
                .set_modified(std::fs::metadata(old)?.modified()?)?;
        } else {
            log::warn!(
                "Source file {} missing, we're assuming it was a deletion lost track of",
                old.display()
            );
            if new.exists() {
                std::fs::remove_file(&new)?;
            }
        }
        Ok(())
    }

    pub fn hard_link(&self, from: &PathBuf, to: &PathBuf) -> Result<()> {
        let old = from.join(self.name.as_str());
        let new = to.join(self.name.as_str());
        if new.exists() {
            std::fs::remove_file(&new)?;
        }
        if old.exists() {
            std::fs::hard_link(old, &new)
                .with_context(|| format!("Failed to deploy {} to {}", self.name, &new.display()))
                .map_err(|e| {
                    if e.root_cause().to_string().contains("os error 17") {
                        e.context(
                            "Hard linking failed because the output folder is on a \
                             different disk or partition than the storage folder.",
                        )
                    } else {
                        e
                    }
                })?;
        } else {
            log::warn!(
                "Source file {} missing, we're assuming it was a deletion lost track of",
                old.display()
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_over_a_hard_link_leaves_its_other_names() {
        let tmp = tempfile::tempdir().unwrap();
        let [from, to, other] = ["from", "to", "other"].map(|d| tmp.path().join(d));
        for dir in [&from, &to, &other] {
            std::fs::create_dir(dir).unwrap();
        }
        let file = File::from(String::from("a.pack"));
        std::fs::write(from.join("a.pack"), "new").unwrap();
        std::fs::write(other.join("a.pack"), "someone else's").unwrap();
        std::fs::hard_link(other.join("a.pack"), to.join("a.pack")).unwrap();
        file.copy(&from, &to).unwrap();
        assert_eq!(std::fs::read(to.join("a.pack")).unwrap(), b"new");
        assert_eq!(std::fs::read(other.join("a.pack")).unwrap(), b"someone else's");

        // The hard link method before, and copies now: the file there is the source itself
        file.hard_link(&from, &to).unwrap();
        file.copy(&from, &to).unwrap();
        std::fs::write(to.join("a.pack"), "changed").unwrap();
        assert_eq!(std::fs::read(from.join("a.pack")).unwrap(), b"new");
    }
}
