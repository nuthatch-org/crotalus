//! The `shed` subcommands.

use anyhow::{Context, Result, bail};
use std::path::Path;
use std::process::Command as Process;

use crate::bazel;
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
    std::env::var("SHED_BAZEL")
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
            "`{}` has proved = false, so there is nothing to prove; use `shed build --unproved`",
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
        bail!("`shed build` needs --unproved; use `shed prove` for a proved build");
    }
    let manifest = Manifest::load(dir)?;
    let resolved = resolve_project(dir, &manifest)?;
    let env = std::env::var("RATTLE_BIN").ok();
    let rattle = unproved::locate_rattle(a.rattle_bin.as_deref(), env.as_deref(), &manifest, dir)?;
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
            "the Rattle compiler {} does not exist; build it with ./bootstrap.sh or pass --rattle-bin",
            program.display()
        );
    }
    if let Some(parent) = opts
        .output
        .as_deref()
        .unwrap_or(Path::new("target/shed/x"))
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
    if let Some(m) = &manifest {
        problems.extend(m.problems().into_iter().map(|p| format!("manifest: {p}")));
        if m.package.rattle.is_none() {
            problems.push("manifest: [package].rattle is not set".into());
        }
        if m.problems().is_empty() {
            match Lock::load(dir) {
                Err(e) => problems.push(format!("lockfile: {e:#}")),
                Ok(lock) => match resolve::resolve(dir, m, lock.as_ref()) {
                    Err(e) => problems.push(format!("dependencies: {e:#}")),
                    Ok(resolved) => match &lock {
                        None => problems
                            .push(format!("lockfile: {LOCKFILE} is missing; run `shed sync`")),
                        Some(_) => {
                            let on_disk =
                                std::fs::read_to_string(dir.join(LOCKFILE)).unwrap_or_default();
                            if on_disk != lockfile::render(&resolved) {
                                problems.push(format!(
                                    "lockfile: {LOCKFILE} is out of date; run `shed sync`"
                                ));
                            }
                        }
                    },
                },
            }
        }
    }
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
