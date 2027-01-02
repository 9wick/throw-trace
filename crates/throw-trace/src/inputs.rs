use crate::cache::hash_bytes;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Inputs {
    pub entries: Vec<PathBuf>,
    pub server: PathBuf,
    pub files: BTreeMap<PathBuf, String>,
    file_probes: BTreeMap<PathBuf, bool>,
    directory_probes: BTreeMap<PathBuf, bool>,
    listings: BTreeMap<PathBuf, Vec<String>>,
    realpaths: BTreeMap<PathBuf, PathBuf>,
}

impl Inputs {
    // Only observations that still hold may be inherited by a graph node.
    pub fn retain_valid(&mut self, root: &Path) -> bool {
        let count = |this: &Self| {
            this.files.len()
                + this.file_probes.len()
                + this.directory_probes.len()
                + this.listings.len()
                + this.realpaths.len()
        };
        let before = count(self);
        self.file_probes.retain(|path, exists| path.is_file() == *exists);
        self.directory_probes.retain(|path, exists| path.is_dir() == *exists);
        self.listings.retain(|path, names| listing(path).is_ok_and(|current| current == *names));
        self.realpaths.retain(|path, target| {
            path.canonicalize().is_ok_and(|actual| {
                root.join(target).canonicalize().is_ok_and(|expected| actual == expected)
            })
        });
        self.files
            .retain(|path, hash| fs::read(path).is_ok_and(|bytes| hash_bytes(&bytes) == *hash));
        count(self) == before
    }
}

fn listing(path: &Path) -> std::io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name();
        if path == Path::new(".") && name == ".throw-trace" {
            continue;
        }
        let ty = entry.file_type()?;
        let kind =
            if ty.is_dir() || (ty.is_symlink() && entry.path().is_dir()) { "d" } else { "f" };
        names.push(format!("{kind}:{}", name.to_string_lossy()));
    }
    names.sort();
    Ok(names)
}
