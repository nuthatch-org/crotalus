//! Command construction for `rattle build --unproved`, following Rattle's `tests/unproved/`.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

use crate::manifest::{Manifest, RattleRef};
use crate::resolve::{Resolved, Source};

/// The standard library's crates, in the order Rattle's README passes them.
pub const LIBRARY_CRATES: [&str; 7] = ["core", "os", "access", "heap", "global", "alloc", "std"];

#[derive(Debug, Clone, Default)]
pub struct Options {
    pub incremental: bool,
    pub watch: bool,
    pub output: Option<PathBuf>,
}

/// Finds the compiler: `--rattle-bin`, then `RATTLE_BIN`, then `[package].rattle` + `build/rattle`.
pub fn locate_rattle(
    explicit: Option<&Path>,
    env: Option<&str>,
    manifest: &Manifest,
    dir: &Path,
) -> Result<PathBuf> {
    if let Some(p) = explicit {
        return Ok(p.to_path_buf());
    }
    if let Some(p) = env.filter(|s| !s.is_empty()) {
        return Ok(PathBuf::from(p));
    }
    match rattle_root(manifest, dir) {
        Some(root) => Ok(root.join("build/rattle")),
        None => bail!(
            "cannot find the Rattle compiler: pass --rattle-bin, set RATTLE_BIN, or set [package].rattle to a path"
        ),
    }
}

pub fn rattle_root(manifest: &Manifest, dir: &Path) -> Option<PathBuf> {
    match manifest.package.rattle.as_ref()? {
        RattleRef::Path(p) => Some(dir.join(p)),
        RattleRef::Table(t) => t.path.as_ref().map(|p| dir.join(p)),
    }
}

/// The arguments after the compiler's path.
pub fn arguments(
    manifest: &Manifest,
    resolved: &Resolved,
    dir: &Path,
    rattle_root: &Path,
    opts: &Options,
) -> Result<Vec<String>> {
    let name = &manifest.package.name;
    let output = opts
        .output
        .clone()
        .unwrap_or_else(|| PathBuf::from("target/shed").join(name));
    let mut a: Vec<String> = vec!["build".into(), "--unproved".into()];
    if opts.incremental {
        a.push("--incremental".into());
    }
    if opts.watch {
        a.push("--watch".into());
    }
    a.extend([
        "--crate-name".into(),
        name.clone(),
        "--output".into(),
        output.display().to_string(),
    ]);
    a.extend(["--library-crates".into(), LIBRARY_CRATES.join(",")]);
    for c in LIBRARY_CRATES {
        a.push(format!(
            "{c}={}",
            rattle_root
                .join(format!("bazel-bin/library/{c}/{c}.rti"))
                .display()
        ));
    }
    let library = "core,std";
    for p in resolved.build_order() {
        let src = match &p.source {
            Source::Path { rel } => dir.join(rel).join("src/lib.rt"),
            _ => {
                let vendored = dir.join(".shed/deps").join(&p.name);
                if !vendored.join("src/lib.rt").exists() {
                    bail!(
                        "`{}` is a git or registry dependency: check it out at {} first (shed v0.1 does not fetch sources)",
                        p.name,
                        vendored.display()
                    );
                }
                vendored.join("src/lib.rt")
            }
        };
        a.push(format!(
            "{}={},{library}{}",
            p.name,
            src.display(),
            deps_suffix(&p.deps)
        ));
    }
    let root = &resolved.packages[&resolved.root];
    let file = if crate::bazel::is_binary(dir) {
        "src/main.rt"
    } else {
        "src/lib.rt"
    };
    if !dir.join(file).exists() {
        bail!("{file} does not exist");
    }
    a.push(format!(
        "{name}={},{library}{}",
        dir.join(file).display(),
        deps_suffix(&root.deps)
    ));
    Ok(a)
}

fn deps_suffix(deps: &[String]) -> String {
    deps.iter().map(|d| format!(",{d}")).collect()
}

pub fn command_line(
    manifest: &Manifest,
    resolved: &Resolved,
    dir: &Path,
    rattle: &Path,
    opts: &Options,
) -> Result<(PathBuf, Vec<String>)> {
    let root = rattle_root(manifest, dir)
        .or_else(|| {
            rattle
                .parent()
                .and_then(Path::parent)
                .map(Path::to_path_buf)
        })
        .context("cannot work out the Rattle workspace for the standard library interfaces")?;
    Ok((
        rattle.to_path_buf(),
        arguments(manifest, resolved, dir, &root, opts)?,
    ))
}
