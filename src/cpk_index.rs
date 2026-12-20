//! Sidecar index that preserves original CPK TOC names across extract/rebuild.
//!
//! eFootball 6.2+ mixes SHA-256 hashed TOC names with plain paths, sometimes
//! inside the same archive. Extraction restores readable paths, so rebuild
//! needs the original TOC name for each file.

use crate::path_resolver::is_hashed_path;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub const INDEX_FILE_NAME: &str = ".efootball_cpk_index.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameMode {
    /// Preserve original hashed/plain TOC names from the extract index.
    /// If no index is present, hash every path for the 6.2+ loader.
    Auto,
    /// Hash every TOC filename.
    HashAll,
    /// Write plain DirName/FileName values.
    Plain,
}

impl NameMode {
    pub fn label(self) -> &'static str {
        match self {
            NameMode::Auto => "Auto (6.2+)",
            NameMode::HashAll => "Hash all",
            NameMode::Plain => "Plain",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CpkIndexEntry {
    pub path: String,
    pub toc: String,
    pub hashed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CpkIndex {
    pub version: u32,
    #[serde(default)]
    pub source_cpk: String,
    pub files: Vec<CpkIndexEntry>,
}

impl CpkIndex {
    pub fn new(source_cpk: impl Into<String>, files: Vec<CpkIndexEntry>) -> Self {
        Self {
            version: 1,
            source_cpk: source_cpk.into(),
            files,
        }
    }

    pub fn by_path(&self) -> HashMap<String, CpkIndexEntry> {
        let mut map = HashMap::with_capacity(self.files.len());
        for entry in &self.files {
            map.insert(normalize_index_path(&entry.path), entry.clone());
        }
        map
    }
}

pub fn normalize_index_path(path: &str) -> String {
    path.replace('\\', "/").trim_matches('/').to_string()
}

pub fn index_path(dir: &Path) -> PathBuf {
    dir.join(INDEX_FILE_NAME)
}

pub fn write_index(dir: &Path, index: &CpkIndex) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let json = serde_json::to_vec_pretty(index)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    fs::write(index_path(dir), json)
}

pub fn load_index(dir: &Path) -> Option<CpkIndex> {
    let path = index_path(dir);
    let raw = fs::read(&path).ok()?;
    serde_json::from_slice(&raw).ok()
}

pub fn toc_is_hashed(raw_path: &str) -> bool {
    let name = raw_path.replace('\\', "/");
    let file = name.rsplit('/').next().unwrap_or(&name);
    is_hashed_path(file) && !name.contains('/')
}
