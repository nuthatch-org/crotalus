//! Dependency resolution and the proved-dependency invariant.

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use crate::lockfile::Lock;
use crate::manifest::{DepSource, Dependency, GitRef, MANIFEST, Manifest};
use crate::registry::{REGISTRY_ENV, Registry};

#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    Root,
    /// Path relative to the root project, with `..` where needed.
    Path {
        rel: String,
    },
    Git {
        url: String,
        commit: String,
        reference: String,
    },
    Registry {
        index: String,
        git: String,
        rev: String,
    },
}

impl Source {
    pub fn lock_string(&self) -> Option<String> {
        match self {
            Source::Root => None,
            Source::Path { rel } => Some(format!("path+{rel}")),
            Source::Git { url, commit, .. } => Some(format!("git+{url}#{commit}")),
            Source::Registry { index, .. } => Some(format!("registry+{index}")),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedPackage {
    pub name: String,
    pub version: String,
    pub source: Source,
    pub checksum: Option<String>,
    pub proved: bool,
    pub deps: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Resolved {
    pub root: String,
    /// Sorted by name.
    pub packages: BTreeMap<String, ResolvedPackage>,
}

impl Resolved {
    /// Everything but the root, in dependency order (dependencies first).
    pub fn build_order(&self) -> Vec<&ResolvedPackage> {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        fn visit<'a>(
            r: &'a Resolved,
            n: &str,
            seen: &mut BTreeSet<String>,
            out: &mut Vec<&'a ResolvedPackage>,
        ) {
            if !seen.insert(n.to_string()) {
                return;
            }
            let p = &r.packages[n];
            for d in &p.deps {
                visit(r, d, seen, out);
            }
            out.push(p);
        }
        visit(self, &self.root, &mut seen, &mut out);
        out.pop();
        out
    }
}

/// Lexically joins and normalizes, so lockfiles do not depend on the filesystem.
pub fn normalize(path: &Path) -> PathBuf {
    let mut parts: Vec<Component> = Vec::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => match parts.last() {
                Some(Component::Normal(_)) => {
                    parts.pop();
                }
                Some(Component::RootDir) => {}
                _ => parts.push(c),
            },
            _ => parts.push(c),
        }
    }
    if parts.is_empty() {
        PathBuf::from(".")
    } else {
        parts.iter().collect()
    }
}

/// SHA-256 over the crate's manifest and its `src`, `specs`, `lemmas` and `proofs` files.
pub fn content_hash(dir: &Path) -> Result<String> {
    let mut files = Vec::new();
    for sub in ["src", "specs", "lemmas", "proofs"] {
        collect(&dir.join(sub), Path::new(sub), &mut files)?;
    }
    files.push((PathBuf::from(MANIFEST), dir.join(MANIFEST)));
    files.sort();
    let mut h = Sha256::new();
    for (rel, abs) in files {
        let data = std::fs::read(&abs).with_context(|| format!("cannot read {}", abs.display()))?;
        h.update(rel.to_string_lossy().as_bytes());
        h.update([0]);
        h.update((data.len() as u64).to_le_bytes());
        h.update(&data);
    }
    Ok(hex::encode(h.finalize()))
}

fn collect(abs: &Path, rel: &Path, out: &mut Vec<(PathBuf, PathBuf)>) -> Result<()> {
    let Ok(rd) = std::fs::read_dir(abs) else {
        return Ok(());
    };
    for e in rd {
        let e = e?;
        let r = rel.join(e.file_name());
        if e.file_type()?.is_dir() {
            collect(&e.path(), &r, out)?;
        } else {
            out.push((r, e.path()));
        }
    }
    Ok(())
}

fn is_commit(s: &str) -> bool {
    s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit())
}

pub struct Resolver<'a> {
    dir: &'a Path,
    lock: Option<&'a Lock>,
    registry_default: Option<String>,
    pkgs: BTreeMap<String, ResolvedPackage>,
}

/// Resolves the project in `dir`. `lock` pins refs that cannot be resolved offline.
pub fn resolve(dir: &Path, manifest: &Manifest, lock: Option<&Lock>) -> Result<Resolved> {
    manifest.validate()?;
    let mut r = Resolver {
        dir,
        lock,
        registry_default: std::env::var(REGISTRY_ENV)
            .ok()
            .filter(|s| !s.is_empty())
            .or(manifest.registry.as_ref().map(|c| c.index.clone())),
        pkgs: BTreeMap::new(),
    };
    let name = manifest.package.name.clone();
    let mut direct = Vec::new();
    for (dn, dep) in &manifest.dependencies {
        r.add(dn, dep, Path::new("."), &name)?;
        direct.push(dn.clone());
    }
    if r.pkgs.contains_key(&name) {
        bail!("package `{name}` depends on a crate with its own name");
    }
    r.pkgs.insert(
        name.clone(),
        ResolvedPackage {
            name: name.clone(),
            version: manifest.package.version.clone(),
            source: Source::Root,
            checksum: None,
            proved: manifest.package.proved,
            deps: direct,
        },
    );
    let resolved = Resolved {
        root: name,
        packages: r.pkgs,
    };
    check_invariant(&resolved)?;
    Ok(resolved)
}

impl Resolver<'_> {
    fn registry(&self, explicit: &Option<String>, name: &str) -> Result<Registry> {
        let spec = explicit.clone().or(self.registry_default.clone()).with_context(|| {
            format!("dependency `{name}` needs a registry: set `registry` on it, `[registry] index` in Rattle.toml, or ${REGISTRY_ENV}")
        })?;
        Registry::open(&spec, self.dir)
    }

    fn locked(&self, name: &str) -> Option<&crate::lockfile::LockPackage> {
        self.lock?.packages.iter().find(|p| p.name == name)
    }

    fn add(&mut self, name: &str, dep: &Dependency, base: &Path, requester: &str) -> Result<()> {
        let declared = dep.declared_proved();
        match dep.source(name)? {
            DepSource::Path(p) => {
                let rel = normalize(&base.join(p));
                let abs = self.dir.join(&rel);
                let manifest = Manifest::load(&abs)
                    .with_context(|| format!("path dependency `{name}` of `{requester}`"))?;
                manifest
                    .validate()
                    .with_context(|| format!("manifest of dependency `{name}`"))?;
                if manifest.package.name != name {
                    bail!(
                        "dependency `{name}` of `{requester}` points at `{}`, whose package is named `{}`",
                        rel.display(),
                        manifest.package.name
                    );
                }
                let proved = manifest.package.proved;
                if declared.is_some_and(|d| d != proved) {
                    bail!(
                        "`{requester}` declares `{name}` as proved = {}, but its own Rattle.toml says proved = {proved}",
                        !proved
                    );
                }
                let source = Source::Path {
                    rel: rel.to_string_lossy().replace('\\', "/"),
                };
                let deps: Vec<String> = manifest.dependencies.keys().cloned().collect();
                let pkg = ResolvedPackage {
                    name: name.into(),
                    version: manifest.package.version.clone(),
                    checksum: Some(content_hash(&abs)?),
                    source,
                    proved,
                    deps,
                };
                if self.insert(pkg)? {
                    for (dn, d) in &manifest.dependencies {
                        self.add(dn, d, &rel, name)?;
                    }
                }
            }
            DepSource::Git { url, reference } => {
                let commit = self.git_commit(name, &url, &reference)?;
                let version = match dep {
                    Dependency::Detailed(d) => d.version.clone(),
                    Dependency::Version(_) => None,
                }
                .unwrap_or_else(|| "0.0.0".into());
                let checksum =
                    hex::encode(Sha256::digest(format!("git+{url}#{commit}").as_bytes()));
                let pkg = ResolvedPackage {
                    name: name.into(),
                    version,
                    source: Source::Git {
                        url,
                        commit,
                        reference: reference.describe(),
                    },
                    checksum: Some(checksum),
                    proved: declared.unwrap_or(true),
                    deps: Vec::new(),
                };
                self.insert(pkg)?;
            }
            DepSource::Registry { version, registry } => {
                let reg = self.registry(&registry, name)?;
                let req = semver::VersionReq::parse(&version)
                    .with_context(|| format!("version requirement of `{name}`"))?;
                if let Some(existing) = self.pkgs.get(name) {
                    let v = semver::Version::parse(&existing.version)?;
                    if !matches!(existing.source, Source::Registry { .. }) || !req.matches(&v) {
                        bail!(
                            "`{requester}` needs `{name}` {req}, which conflicts with {} already chosen",
                            existing.version
                        );
                    }
                    return Ok(());
                }
                let preferred = self.locked(name).map(|p| p.version.clone());
                let entry = reg.select(name, &req, preferred.as_deref())?;
                if declared.is_some_and(|d| d != entry.proved) {
                    bail!(
                        "`{requester}` declares `{name}` as proved = {}, but the registry lists it as proved = {}",
                        !entry.proved,
                        entry.proved
                    );
                }
                let pkg = ResolvedPackage {
                    name: name.into(),
                    version: entry.vers.clone(),
                    source: Source::Registry {
                        index: reg.spec.clone(),
                        git: entry.git.clone(),
                        rev: entry.rev.clone(),
                    },
                    checksum: Some(entry.checksum.clone()),
                    proved: entry.proved,
                    deps: {
                        let mut d: Vec<String> =
                            entry.deps.iter().map(|d| d.name.clone()).collect();
                        d.sort();
                        d
                    },
                };
                if self.insert(pkg)? {
                    for d in &entry.deps {
                        let dep = Dependency::Detailed(crate::manifest::DepDetail {
                            version: Some(d.req.clone()),
                            registry: Some(reg.spec.clone()),
                            proved: d.proved,
                            ..Default::default()
                        });
                        self.add(&d.name, &dep, base, name)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Returns whether the package is new. A second sighting must be the same package.
    fn insert(&mut self, pkg: ResolvedPackage) -> Result<bool> {
        match self.pkgs.get(&pkg.name) {
            None => {
                self.pkgs.insert(pkg.name.clone(), pkg);
                Ok(true)
            }
            Some(old) if old.source == pkg.source && old.version == pkg.version => Ok(false),
            Some(old) => bail!(
                "crate `{}` is required from two different places ({} {} and {} {}); a crate is identified by its name alone",
                pkg.name,
                old.source.lock_string().unwrap_or_default(),
                old.version,
                pkg.source.lock_string().unwrap_or_default(),
                pkg.version
            ),
        }
    }

    fn git_commit(&self, name: &str, url: &str, reference: &GitRef) -> Result<String> {
        if let GitRef::Rev(r) = reference
            && is_commit(r)
        {
            return Ok(r.to_ascii_lowercase());
        }
        let described = reference.describe();
        if let Some(p) = self.locked(name)
            && p.reference.as_deref() == Some(&described)
            && p.source
                .as_deref()
                .is_some_and(|s| s.starts_with(&format!("git+{url}#")))
            && let Some(c) = &p.commit
        {
            return Ok(c.clone());
        }
        let (GitRef::Rev(r) | GitRef::Tag(r) | GitRef::Branch(r)) = reference;
        let out = Command::new("git")
            .args(["ls-remote", url, r])
            .output()
            .context("cannot run git")?;
        let text = String::from_utf8_lossy(&out.stdout);
        text.lines()
            .next()
            .and_then(|l| l.split_whitespace().next())
            .filter(|c| is_commit(c))
            .map(str::to_string)
            .with_context(|| format!("cannot pin `{name}`: `{r}` of {url} is not a full commit hash, and `git ls-remote` could not resolve it; use a full `rev`"))
    }
}

/// A proved crate cannot depend, directly or transitively, on an unproved one.
pub fn check_invariant(r: &Resolved) -> Result<()> {
    let mut parent: BTreeMap<&str, &str> = BTreeMap::new();
    let mut queue = VecDeque::from([r.root.as_str()]);
    let mut seen = BTreeSet::from([r.root.as_str()]);
    let mut bad: Option<(&str, &str)> = None;
    while let Some(n) = queue.pop_front() {
        let p = &r.packages[n];
        for d in &p.deps {
            let dp = r
                .packages
                .get(d)
                .with_context(|| format!("`{n}` depends on `{d}`, which was not resolved"))?;
            if p.proved && !dp.proved && bad.is_none() {
                bad = Some((n, d));
            }
            if seen.insert(d.as_str()) {
                parent.insert(d.as_str(), n);
                queue.push_back(d.as_str());
            }
        }
    }
    let Some((from, to)) = bad else { return Ok(()) };
    let mut chain = vec![to, from];
    while let Some(p) = parent.get(chain.last().copied().unwrap()) {
        chain.push(p);
    }
    chain.reverse();
    bail!(
        "proved crate `{from}` cannot depend on unproved crate `{to}` (dependency chain: {}). \
         Either make `{to}` proved, or set `proved = false` on `{from}`{}",
        chain.join(" -> "),
        if from == r.root {
            " in [package]"
        } else {
            " (and everything above it)"
        }
    )
}
