//! A git-backed (or local directory) community registry index.
//!
//! Each crate has one file of JSON lines, one line per published version, at a prefix-sharded path:
//! `1/a`, `2/ab`, `3/a/abc`, and `ab/cd/abcdef` for longer names.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;

pub const REGISTRY_ENV: &str = "CROTALUS_REGISTRY";

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct IndexDep {
    pub name: String,
    pub req: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proved: Option<bool>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct IndexEntry {
    pub name: String,
    pub vers: String,
    pub git: String,
    pub rev: String,
    pub checksum: String,
    pub proved: bool,
    #[serde(default)]
    pub deps: Vec<IndexDep>,
    #[serde(default)]
    pub yanked: bool,
}

/// The index path of a crate, relative to the index root.
pub fn index_path(name: &str) -> PathBuf {
    let n = name.len();
    match n {
        0 => PathBuf::new(),
        1 => PathBuf::from("1").join(name),
        2 => PathBuf::from("2").join(name),
        3 => PathBuf::from("3").join(&name[..1]).join(name),
        _ => PathBuf::from(&name[..2]).join(&name[2..4]).join(name),
    }
}

#[derive(Debug, Clone)]
pub struct Registry {
    /// The location as configured, which the lockfile records.
    pub spec: String,
    root: PathBuf,
}

impl Registry {
    /// Opens a local directory index, or clones a git index into the cache.
    pub fn open(spec: &str, base: &Path) -> Result<Registry> {
        let local = base.join(spec);
        if local.is_dir() {
            return Ok(Registry {
                spec: spec.to_string(),
                root: local,
            });
        }
        if spec.contains("://") || spec.starts_with("git@") || spec.ends_with(".git") {
            return Ok(Registry {
                spec: spec.to_string(),
                root: fetch_git(spec)?,
            });
        }
        bail!("registry index `{spec}` is not a directory or a git URL")
    }

    pub fn entries(&self, name: &str) -> Result<Vec<IndexEntry>> {
        let path = self.root.join(index_path(name));
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(_) => bail!("crate `{name}` is not in registry `{}`", self.spec),
        };
        let mut out = Vec::new();
        for (i, line) in text
            .lines()
            .enumerate()
            .filter(|(_, l)| !l.trim().is_empty())
        {
            let e: IndexEntry = serde_json::from_str(line)
                .with_context(|| format!("{}:{}: bad index line", path.display(), i + 1))?;
            out.push(e);
        }
        Ok(out)
    }

    /// The highest non-yanked version matching `req`, preferring `preferred` when it matches.
    pub fn select(
        &self,
        name: &str,
        req: &semver::VersionReq,
        preferred: Option<&str>,
    ) -> Result<IndexEntry> {
        let mut found: Vec<(semver::Version, IndexEntry)> = Vec::new();
        for e in self.entries(name)? {
            if e.yanked {
                continue;
            }
            if let Ok(v) = semver::Version::parse(&e.vers)
                && req.matches(&v)
            {
                found.push((v, e));
            }
        }
        found.sort_by(|a, b| a.0.cmp(&b.0));
        if let Some(p) = preferred
            && let Some((_, e)) = found.iter().find(|(_, e)| e.vers == p)
        {
            return Ok(e.clone());
        }
        match found.pop() {
            Some((_, e)) => Ok(e),
            None => bail!(
                "no non-yanked version of `{name}` in registry `{}` matches `{req}`",
                self.spec
            ),
        }
    }
}

fn fetch_git(url: &str) -> Result<PathBuf> {
    let home = std::env::var_os("CROTALUS_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".crotalus")))
        .context("set CROTALUS_HOME or HOME to cache git registries")?;
    let dir = home
        .join("registry")
        .join(hex::encode(&Sha256::digest(url.as_bytes())[..8]));
    let status = if dir.join(".git").is_dir() {
        Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["pull", "--ff-only", "--quiet"])
            .status()
    } else {
        std::fs::create_dir_all(&dir)?;
        Command::new("git")
            .args(["clone", "--depth", "1", "--quiet", url])
            .arg(&dir)
            .status()
    };
    match status {
        Ok(s) if s.success() => Ok(dir),
        _ => bail!("cannot fetch registry index from `{url}`"),
    }
}
