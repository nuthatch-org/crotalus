//! The `crotalus` subcommands.

use anyhow::{Context, Result, bail};
use std::path::Path;
use std::process::Command as Process;

use crate::bazel;
use crate::doctor;
use crate::hygiene;
use crate::lockfile::{self, LOCKFILE, Lock};
use crate::manifest::{
    DepDetail, Dependency, MANIFEST, Manifest, Package, RattleRef, valid_identifier,
};
use crate::resolve::{self, Resolved};
use crate::unproved;
use crate::{AddArgs, BuildArgs, InitArgs};

fn resolve_project(dir: &Path, manifest: &Manifest) -> Result<Resolved> {
    let lock = Lock::load(dir).ok().flatten();
    resolve::resolve(dir, manifest, lock.as_ref())
}

fn write_generated(dir: &Path, manifest: &Manifest, resolved: &Resolved) -> Result<()> {
    lockfile::write(dir, resolved)?;
    bazel::write_all(dir, manifest, resolved)
}

pub fn init(dir: &Path, a: &InitArgs) -> Result<i32> {
    if dir.join(MANIFEST).exists() {
        bail!("{MANIFEST} already exists in {}", dir.display());
    }
    std::fs::create_dir_all(dir)?;
    let name = match &a.name {
        Some(n) => n.clone(),
        None => {
            let abs = std::fs::canonicalize(dir)?;

            abs.file_name()
                .map(|n| n.to_string_lossy().replace('-', "_"))
                .unwrap_or_default()
        }
    };
    if !valid_identifier(&name) {
        bail!(
            "`{name}` is not a valid crate name; pass --name with letters, digits and underscores"
        );
    }
    let manifest = Manifest {
        package: Package {
            name,
            version: "0.1.0".into(),
            edition: Some("2024".into()),
            proved: true,
            description: None,
            license: None,
            repository: None,
            rattle: Some(RattleRef::Path(a.rattle_path.clone())),
        },
        dependencies: Default::default(),
        build: None,
        registry: None,
    };
    for d in ["src", "specs", "proofs", "lemmas"] {
        std::fs::create_dir_all(dir.join(d))?;
    }
    if a.bin {
        std::fs::write(dir.join("src/main.rt"), "fn main() {}\n")?;
    } else {
        std::fs::write(dir.join("src/lib.rt"), "\n")?;
    }
    std::fs::write(dir.join(".gitignore"), bazel::gitignore())?;
    std::fs::write(
        dir.join(".bazelversion"),
        format!("{}\n", bazel::BAZEL_VERSION),
    )?;
    std::fs::write(dir.join(".bazelrc"), bazel::bazelrc(&a.rattle_path))?;
    manifest.save(dir)?;
    let resolved = resolve_project(dir, &manifest)?;
    write_generated(dir, &manifest, &resolved)?;
    println!(
        "Created {} `{}`",
        if a.bin { "binary" } else { "library" },
        manifest.package.name
    );
    Ok(0)
}

pub fn add(dir: &Path, a: &AddArgs) -> Result<i32> {
    let mut manifest = Manifest::load(dir)?;
    let mut detail = DepDetail::default();
    if let Some(p) = &a.path {
        detail.path = Some(p.clone());
    } else if let Some(g) = &a.git {
        detail.git = Some(g.clone());
        detail.rev = a.rev.clone();
        detail.tag = a.tag.clone();
        detail.branch = a.branch.clone();
    } else if let Some(v) = &a.version {
        detail.version = Some(v.clone());
        detail.registry = a.registry.clone();
    } else {
        bail!(
            "say where `{}` comes from: --path, --git (with --rev, --tag or --branch) or --version",
            a.dep
        );
    }
    if a.unproved {
        detail.proved = Some(false);
    }
    let dep = if detail.version.is_some() && detail.registry.is_none() && detail.proved.is_none() {
        Dependency::Version(detail.version.clone().unwrap_or_default())
    } else {
        Dependency::Detailed(detail)
    };
    manifest.dependencies.insert(a.dep.clone(), dep);
    manifest.validate()?;
    // Resolving first means a rejected dependency leaves every file untouched.
    let resolved = resolve_project(dir, &manifest)?;
    manifest.save(dir)?;
    write_generated(dir, &manifest, &resolved)?;
    println!("Added `{}`", a.dep);
    Ok(0)
}

pub fn sync(dir: &Path) -> Result<i32> {
    let manifest = Manifest::load(dir)?;
    let resolved = resolve_project(dir, &manifest)?;
    write_generated(dir, &manifest, &resolved)?;
    println!("Synced {} package(s)", resolved.packages.len());
    Ok(0)
}

fn bazel_program() -> String {
    std::env::var("CROTALUS_BAZEL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "bazel".into())
}

fn exit_code(status: std::process::ExitStatus) -> i32 {
    status.code().unwrap_or(1)
}

pub fn prove(dir: &Path) -> Result<i32> {
    sync(dir)?;
    let manifest = Manifest::load(dir)?;
    if !manifest.package.proved {
        bail!(
            "`{}` has proved = false, so there is nothing to prove; use `crotalus build --unproved`",
            manifest.package.name
        );
    }
    let status = Process::new(bazel_program())
        .args(bazel::prove_args(&manifest))
        .current_dir(dir)
        .status()
        .context("cannot run bazel")?;
    Ok(exit_code(status))
}

pub fn dev(dir: &Path, only: Option<&str>) -> Result<i32> {
    let manifest = Manifest::load(dir)?;
    if !manifest.package.proved {
        bail!(
            "`{}` has proved = false, and an unproved crate has no .dev target",
            manifest.package.name
        );
    }
    let status = Process::new(bazel_program())
        .args(bazel::dev_args(&manifest, only))
        .current_dir(dir)
        .status()
        .context("cannot run bazel")?;
    Ok(exit_code(status))
}

pub fn build(dir: &Path, a: &BuildArgs) -> Result<i32> {
    if !a.unproved {
        bail!("`crotalus build` needs --unproved; use `crotalus prove` for a proved build");
    }
    let manifest = Manifest::load(dir)?;
    let resolved = resolve_project(dir, &manifest)?;
    let rattle_bin = std::env::var("RATTLE_BIN").ok();
    let rattle_home = std::env::var("RATTLE_HOME").ok();
    let hints = unproved::Hints {
        explicit: a.rattle_bin.as_deref(),
        rattle_bin: rattle_bin.as_deref(),
        rattle_home: rattle_home.as_deref(),
    };
    let rattle = unproved::locate_rattle(hints, &manifest, dir)?;
    let opts = unproved::Options {
        incremental: a.incremental,
        watch: a.watch,
        output: a.output.clone(),
    };
    let (program, args) = unproved::command_line(&manifest, &resolved, dir, &rattle, &opts)?;
    if a.dry_run {
        println!("{} {}", program.display(), args.join(" "));
        return Ok(0);
    }
    if !program.exists() {
        bail!(
            "the Rattle compiler {} does not exist; build it with ./bootstrap.sh or pass --rattle-bin (`crotalus doctor` shows where crotalus looks)",
            program.display()
        );
    }
    if let Some(parent) = opts
        .output
        .as_deref()
        .unwrap_or(Path::new("target/crotalus/x"))
        .parent()
    {
        std::fs::create_dir_all(dir.join(parent)).ok();
    }
    let status = Process::new(program)
        .args(args)
        .current_dir(dir)
        .status()
        .context("cannot run the Rattle compiler")?;
    Ok(exit_code(status))
}

pub fn check(dir: &Path) -> Result<i32> {
    let problems = check_problems(dir);
    if problems.is_empty() {
        println!("ok");
        return Ok(0);
    }
    for p in &problems {
        eprintln!("error: {p}");
    }
    eprintln!("{} problem(s) found", problems.len());
    Ok(1)
}

/// Everything `crotalus check` finds wrong with the project in `dir`, without the network.
fn check_problems(dir: &Path) -> Vec<String> {
    let mut problems: Vec<String> = Vec::new();
    let manifest = match Manifest::load(dir) {
        Ok(m) => Some(m),
        Err(e) => {
            problems.push(format!("{e:#}"));
            None
        }
    };
    let has_lib = dir.join("src/lib.rt").is_file();
    let has_main = dir.join("src/main.rt").is_file();
    if !has_lib && !has_main {
        problems.push("layout: neither src/lib.rt nor src/main.rt exists".into());
    }
    for d in ["specs", "proofs"] {
        if !dir.join(d).is_dir() {
            problems.push(format!("layout: directory {d}/ is missing"));
        }
    }
    let Some(m) = manifest else {
        return problems;
    };
    let manifest_problems = m.problems();
    problems.extend(manifest_problems.iter().map(|p| format!("manifest: {p}")));
    if m.package.rattle.is_none() {
        problems.push("manifest: [package].rattle is not set".into());
    }
    let resolved = if manifest_problems.is_empty() {
        check_graph(dir, &m, &mut problems)
    } else {
        None
    };
    // Proof hygiene: every proved package on disk, or just the root if the graph is unknown.
    let findings = match &resolved {
        Some(r) => hygiene::check_graph(dir, r),
        None if m.package.proved => hygiene::check_package(dir, Path::new("")),
        None => Ok(Vec::new()),
    };
    match findings {
        Ok(f) => problems.extend(f.iter().map(ToString::to_string)),
        Err(e) => problems.push(format!("proof hygiene: {e:#}")),
    }
    problems
}

/// Resolves the graph, checks the invariant and the lockfile, and returns the graph if it resolved.
fn check_graph(dir: &Path, m: &Manifest, problems: &mut Vec<String>) -> Option<Resolved> {
    let sync = format!(
        "{LOCKFILE} is out of date or was edited by hand; run `crotalus sync` to regenerate it"
    );
    let lock = match Lock::load(dir) {
        Ok(lock) => lock,
        Err(e) => {
            problems.push(format!(
                "lockfile: {e:#}; run `crotalus sync` to regenerate it"
            ));
            None
        }
    };
    let resolved = match resolve::resolve_graph(dir, m, lock.as_ref()) {
        Ok(r) => r,
        Err(e) => {
            problems.push(format!("dependencies: {e:#}"));
            return None;
        }
    };
    match resolve::invariant_violations(&resolved) {
        Ok(v) => problems.extend(v.iter().map(|v| format!("invariant: {v}"))),
        Err(e) => problems.push(format!("invariant: {e:#}")),
    }
    match &lock {
        None if dir.join(LOCKFILE).exists() => {}
        None => problems.push(format!(
            "lockfile: {LOCKFILE} is missing; run `crotalus sync`"
        )),
        Some(lock) => {
            let issues = lock.problems(&resolved);
            let on_disk = std::fs::read_to_string(dir.join(LOCKFILE)).unwrap_or_default();
            problems.extend(issues.iter().map(|i| format!("lockfile: {i}")));
            if !issues.is_empty() || on_disk != lockfile::render(&resolved) {
                problems.push(format!("lockfile: {sync}"));
            }
        }
    }
    Some(resolved)
}

pub fn doctor(dir: &Path) -> Result<i32> {
    Ok(doctor::run(dir, &doctor::Environment::from_env()))
}
