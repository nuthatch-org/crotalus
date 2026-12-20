//! `Rattle.toml`: parsing, validation and serialization.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

pub const MANIFEST: &str = "Rattle.toml";
pub const EDITIONS: [&str; 4] = ["2015", "2018", "2021", "2024"];

fn yes() -> bool {
    true
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub package: Package,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dependencies: BTreeMap<String, Dependency>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<Build>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registry: Option<RegistryConfig>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub name: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edition: Option<String>,
    #[serde(default = "yes")]
    pub proved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rattle: Option<RattleRef>,
}

/// Where the Rattle compiler workspace lives.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(untagged)]
pub enum RattleRef {
    Path(String),
    Table(RattleTable),
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct RattleTable {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(untagged)]
pub enum Dependency {
    Version(String),
    Detailed(DepDetail),
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct DepDetail {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registry: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proved: Option<bool>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct Build {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub o3: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whole_program: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threads: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof_megabytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fuel: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack_size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub with_tests: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proves_on_build: Option<bool>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct RegistryConfig {
    /// A local directory or git URL holding the registry index.
    pub index: String,
}

/// How a dependency is obtained.
#[derive(Debug, Clone, PartialEq)]
pub enum DepSource {
    Path(String),
    Git {
        url: String,
        reference: GitRef,
    },
    Registry {
        version: String,
        registry: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum GitRef {
    Rev(String),
    Tag(String),
    Branch(String),
}

impl GitRef {
    pub fn describe(&self) -> String {
        match self {
            GitRef::Rev(r) => format!("rev:{r}"),
            GitRef::Tag(r) => format!("tag:{r}"),
            GitRef::Branch(r) => format!("branch:{r}"),
        }
    }
}

impl Dependency {
    pub fn declared_proved(&self) -> Option<bool> {
        match self {
            Dependency::Version(_) => None,
            Dependency::Detailed(d) => d.proved,
        }
    }

    pub fn source(&self, name: &str) -> Result<DepSource> {
        let d = match self {
            Dependency::Version(v) => {
                return Ok(DepSource::Registry {
                    version: v.clone(),
                    registry: None,
                });
            }
            Dependency::Detailed(d) => d,
        };
        let kinds = [d.path.is_some(), d.git.is_some(), d.version.is_some()];
        if kinds.iter().filter(|k| **k).count() != 1 {
            bail!("dependency `{name}` must have exactly one of `path`, `git` or `version`");
        }
        if let Some(p) = &d.path {
            if d.rev.is_some() || d.tag.is_some() || d.branch.is_some() || d.registry.is_some() {
                bail!("path dependency `{name}` cannot have `rev`, `tag`, `branch` or `registry`");
            }
            return Ok(DepSource::Path(p.clone()));
        }
        if let Some(url) = &d.git {
            if d.registry.is_some() {
                bail!("git dependency `{name}` cannot have `registry`");
            }
            let refs = [
                d.rev.clone().map(GitRef::Rev),
                d.tag.clone().map(GitRef::Tag),
                d.branch.clone().map(GitRef::Branch),
            ];
            let mut refs: Vec<GitRef> = refs.into_iter().flatten().collect();
            return match refs.len() {
                1 => Ok(DepSource::Git {
                    url: url.clone(),
                    reference: refs.remove(0),
                }),
                0 => bail!("git dependency `{name}` needs one of `rev`, `tag` or `branch`"),
                _ => {
                    bail!("git dependency `{name}` has more than one of `rev`, `tag` and `branch`")
                }
            };
        }
        if d.rev.is_some() || d.tag.is_some() || d.branch.is_some() {
            bail!("registry dependency `{name}` cannot have `rev`, `tag` or `branch`");
        }
        Ok(DepSource::Registry {
            version: d.version.clone().unwrap_or_default(),
            registry: d.registry.clone(),
        })
    }
}

pub fn valid_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Manifest> {
        toml::from_str(text).map_err(|e| anyhow::anyhow!("invalid {MANIFEST}: {}", e.message()))
    }

    pub fn load(dir: &Path) -> Result<Manifest> {
        let path = dir.join(MANIFEST);
        let text = std::fs::read_to_string(&path).with_context(|| {
            format!("cannot read {}; run `crotalus init` first", path.display())
        })?;
        Self::parse(&text).with_context(|| path.display().to_string())
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        let text = toml::to_string(self).context("cannot serialize manifest")?;
        std::fs::write(dir.join(MANIFEST), text).context("cannot write Rattle.toml")
    }

    /// Every problem with the manifest itself, without touching the disk.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        let p = &self.package;
        if !valid_identifier(&p.name) {
            out.push(format!(
                "package name `{}` is not a valid crate identifier",
                p.name
            ));
        }
        if let Err(e) = semver::Version::parse(&p.version) {
            out.push(format!(
                "package version `{}` is not valid semver: {e}",
                p.version
            ));
        }
        if let Some(e) = &p.edition
            && !EDITIONS.contains(&e.as_str())
        {
            out.push(format!(
                "edition `{e}` is not one of {}",
                EDITIONS.join(", ")
            ));
        }
        if let Some(RattleRef::Table(t)) = &p.rattle {
            let n = [t.path.is_some(), t.git.is_some(), t.version.is_some()]
                .iter()
                .filter(|b| **b)
                .count();
            if n != 1 {
                out.push(
                    "[package].rattle must have exactly one of `path`, `git` or `version`".into(),
                );
            }
            if t.git.is_some() && t.rev.is_none() {
                out.push("[package].rattle with `git` needs `rev`".into());
            }
        }
        for (name, dep) in &self.dependencies {
            if !valid_identifier(name) {
                out.push(format!(
                    "dependency name `{name}` is not a valid crate identifier"
                ));
            }
            match dep.source(name) {
                Err(e) => out.push(e.to_string()),
                Ok(DepSource::Registry { version, .. }) => {
                    if let Err(e) = semver::VersionReq::parse(&version) {
                        out.push(format!(
                            "dependency `{name}` has invalid version requirement `{version}`: {e}"
                        ));
                    }
                }
                Ok(_) => {}
            }
        }
        if let Some(b) = &self.build {
            if b.whole_program == Some(true) && b.o3 != Some(true) {
                out.push("[build] `whole_program = true` requires `o3 = true`".into());
            }
            if b.o3 == Some(true) && b.fuel.is_some_and(|f| f != -1) {
                out.push("[build] `fuel` cannot be set together with `o3 = true`".into());
            }
        }
        out
    }

    pub fn validate(&self) -> Result<()> {
        let problems = self.problems();
        if problems.is_empty() {
            Ok(())
        } else {
            bail!("{}", problems.join("\n"))
        }
    }
}
