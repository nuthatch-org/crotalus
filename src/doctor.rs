//! `crotalus doctor`: checks the tools and the project, and says how to fix what is wrong.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::bazel;
use crate::lockfile::{self, LOCKFILE, Lock};
use crate::manifest::{MANIFEST, Manifest};
use crate::resolve;
use crate::unproved::{self, Hints, Origin};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    Warn,
    Fail,
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Status::Ok => "[ok]",
            Status::Warn => "[warn]",
            Status::Fail => "[fail]",
        })
    }
}

/// One line of the report, with an optional hint on how to fix it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub status: Status,
    pub topic: &'static str,
    pub message: String,
    pub hint: Option<String>,
}

impl Item {
    fn new(status: Status, topic: &'static str, message: impl Into<String>) -> Item {
        Item {
            status,
            topic,
            message: message.into(),
            hint: None,
        }
    }

    fn ok(topic: &'static str, message: impl Into<String>) -> Item {
        Item::new(Status::Ok, topic, message)
    }

    fn warn(topic: &'static str, message: impl Into<String>) -> Item {
        Item::new(Status::Warn, topic, message)
    }

    fn fail(topic: &'static str, message: impl Into<String>) -> Item {
        Item::new(Status::Fail, topic, message)
    }

    fn hint(mut self, hint: impl Into<String>) -> Item {
        self.hint = Some(hint.into());
        self
    }
}

impl fmt::Display for Item {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}: {}", self.status, self.topic, self.message)?;
        if let Some(h) = &self.hint {
            write!(f, "\n       hint: {h}")?;
        }
        Ok(())
    }
}

/// What the checks read from the environment, so tests can supply their own.
#[derive(Debug, Clone, Default)]
pub struct Environment {
    /// The `bazel` program (`$CROTALUS_BAZEL`, default `bazel`).
    pub bazel: String,
    /// The `git` program.
    pub git: String,
    pub rattle_bin: Option<String>,
    pub rattle_home: Option<String>,
}

impl Environment {
    pub fn from_env() -> Environment {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        Environment {
            bazel: var("CROTALUS_BAZEL").unwrap_or_else(|| "bazel".into()),
            git: "git".into(),
            rattle_bin: var("RATTLE_BIN"),
            rattle_home: var("RATTLE_HOME"),
        }
    }
}

/// Every check, in the order they are printed.
pub fn diagnose(dir: &Path, env: &Environment) -> Vec<Item> {
    let manifest = Manifest::load(dir);
    let mut items = vec![
        tool(
            "bazel",
            &env.bazel,
            dir,
            Status::Fail,
            "install Bazelisk (https://github.com/bazelbuild/bazelisk) as `bazel` on your PATH, or set CROTALUS_BAZEL; `crotalus prove` and `crotalus dev` need it",
        ),
        tool(
            "git",
            &env.git,
            dir,
            Status::Warn,
            "install git; crotalus needs it for git dependencies and git registries",
        ),
        compiler(dir, env, manifest.as_ref().ok()),
    ];
    items.extend(project(dir, manifest));
    items
}

/// Runs `program --version` and reports its first line.
fn tool(topic: &'static str, program: &str, dir: &Path, missing: Status, hint: &str) -> Item {
    let mut cmd = Command::new(program);
    cmd.arg("--version");
    // Bazelisk picks the version from `.bazelversion`, so ask from inside the project.
    if dir.is_dir() {
        cmd.current_dir(dir);
    }
    match cmd.output() {
        Err(_) => {
            Item::new(missing, topic, format!("`{program}` was not found in PATH")).hint(hint)
        }
        Ok(out) if !out.status.success() => {
            let err = String::from_utf8_lossy(&out.stderr);
            let first = err.lines().next().unwrap_or("").trim();
            Item::new(
                missing,
                topic,
                format!("`{program} --version` failed ({}): {first}", out.status),
            )
            .hint(hint)
        }
        Ok(out) => {
            let text = String::from_utf8_lossy(&out.stdout);
            let version = text.lines().next().unwrap_or("").trim();
            Item::ok(topic, format!("{version} ({program})"))
        }
    }
}

const COMPILER_HINT: &str = "set RATTLE_HOME to your Rattle checkout and run ./bootstrap.sh there to build build/rattle, or set RATTLE_BIN to the compiler";

fn compiler(dir: &Path, env: &Environment, manifest: Option<&Manifest>) -> Item {
    let topic = "rattle";
    let hints = Hints {
        explicit: None,
        rattle_bin: env.rattle_bin.as_deref(),
        rattle_home: env.rattle_home.as_deref(),
    };
    let Some((path, origin)) = unproved::find_rattle(hints, manifest, dir) else {
        return Item::fail(
            topic,
            "cannot find the Rattle compiler: RATTLE_BIN and RATTLE_HOME are unset, and there is no [package].rattle path",
        )
        .hint(COMPILER_HINT);
    };
    // Normalized for display only: checks go through the path as given, symlinks and all.
    let display_path = resolve::normalize(&path);
    let shown = display_path.display();
    let next_step = match origin {
        Origin::RattleBin => {
            "point RATTLE_BIN at the compiler, or unset it to use RATTLE_HOME".into()
        }
        Origin::RattleHome | Origin::Manifest => {
            let root = display_path
                .parent()
                .and_then(Path::parent)
                .unwrap_or(&display_path);
            format!(
                "run ./bootstrap.sh in {} to build the compiler, or set RATTLE_HOME to a Rattle checkout that has build/rattle",
                root.display()
            )
        }
        Origin::Flag => COMPILER_HINT.into(),
    };
    if !path.is_file() {
        Item::fail(topic, format!("{shown} (from {origin}) does not exist")).hint(next_step)
    } else if !is_executable(&path) {
        Item::fail(topic, format!("{shown} (from {origin}) is not executable"))
            .hint(format!("chmod +x {shown}"))
    } else {
        Item::ok(topic, format!("{shown} (from {origin})"))
    }
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

fn project(dir: &Path, manifest: anyhow::Result<Manifest>) -> Vec<Item> {
    if !dir.join(MANIFEST).exists() {
        return vec![
            Item::warn("project", format!("no {MANIFEST} in {}", dir.display()))
                .hint("run `crotalus init` to create a project here, or pass -C DIR"),
        ];
    }
    let manifest = match manifest {
        Ok(m) => m,
        Err(e) => {
            return vec![Item::fail("manifest", format!("{e:#}")).hint(format!("fix {MANIFEST}"))];
        }
    };
    let problems = manifest.problems();
    if !problems.is_empty() {
        return vec![Item::fail("manifest", problems.join("; ")).hint(format!("fix {MANIFEST}"))];
    }
    let mut items = vec![Item::ok(
        "manifest",
        format!(
            "{MANIFEST} is valid (`{}` {})",
            manifest.package.name, manifest.package.version
        ),
    )];
    let sync = "run `crotalus sync`";
    let lock = match Lock::load(dir) {
        Ok(lock) => lock,
        Err(e) => {
            items.push(Item::fail("lockfile", format!("{e:#}")).hint(sync));
            None
        }
    };
    let resolved = match resolve::resolve(dir, &manifest, lock.as_ref()) {
        Ok(r) => r,
        Err(e) => {
            items.push(Item::fail("dependencies", format!("{e:#}")));
            return items;
        }
    };
    match &lock {
        None if dir.join(LOCKFILE).exists() => {}
        None => items.push(Item::warn("lockfile", format!("{LOCKFILE} is missing")).hint(sync)),
        Some(l) => {
            let on_disk = std::fs::read_to_string(dir.join(LOCKFILE)).unwrap_or_default();
            if l.problems(&resolved).is_empty() && on_disk == lockfile::render(&resolved) {
                items.push(Item::ok(
                    "lockfile",
                    format!(
                        "{LOCKFILE} is up to date ({} package(s))",
                        resolved.packages.len()
                    ),
                ));
            } else {
                items.push(Item::warn("lockfile", format!("{LOCKFILE} is out of date")).hint(sync));
            }
        }
    }
    let expected = [
        (
            "MODULE.bazel",
            bazel::module_bazel(&manifest, &resolved).ok(),
        ),
        (
            "BUILD.bazel",
            Some(bazel::build_bazel(
                &manifest,
                &resolved,
                bazel::is_binary(dir),
            )),
        ),
    ];
    for (file, want) in expected {
        let path: PathBuf = dir.join(file);
        let item = match std::fs::read_to_string(&path) {
            Err(_) => Item::warn("bazel files", format!("{file} is missing")).hint(sync),
            Ok(text) if Some(&text) != want.as_ref() => {
                Item::warn("bazel files", format!("{file} is out of date")).hint(sync)
            }
            Ok(_) => Item::ok("bazel files", format!("{file} is up to date")),
        };
        items.push(item);
    }
    items
}

/// Prints the report and returns the exit code: 1 if anything failed.
pub fn run(dir: &Path, env: &Environment) -> i32 {
    let items = diagnose(dir, env);
    for item in &items {
        println!("{item}");
    }
    let count = |s: Status| items.iter().filter(|i| i.status == s).count();
    let (fails, warns) = (count(Status::Fail), count(Status::Warn));
    if fails > 0 {
        println!("\n{fails} check(s) failed, {warns} warning(s)");
        1
    } else {
        println!("\nall checks passed, {warns} warning(s)");
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn env() -> Environment {
        Environment {
            bazel: "/nonexistent/bazel".into(),
            git: "/nonexistent/git".into(),
            rattle_bin: None,
            rattle_home: None,
        }
    }

    fn find<'a>(items: &'a [Item], topic: &str) -> Vec<&'a Item> {
        items.iter().filter(|i| i.topic == topic).collect()
    }

    #[cfg(unix)]
    fn script(dir: &Path, name: &str, body: &str) -> String {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.to_string_lossy().into_owned()
    }

    #[test]
    fn missing_tools_fail_bazel_and_warn_git() {
        let d = TempDir::new().unwrap();
        let items = diagnose(d.path(), &env());
        let bazel = find(&items, "bazel")[0];
        assert_eq!(bazel.status, Status::Fail);
        assert!(bazel.message.contains("not found in PATH"));
        assert!(bazel.hint.as_deref().unwrap().contains("Bazelisk"));
        assert_eq!(find(&items, "git")[0].status, Status::Warn);
    }

    #[test]
    fn no_compiler_and_no_project() {
        let d = TempDir::new().unwrap();
        let items = diagnose(d.path(), &env());
        let rattle = find(&items, "rattle")[0];
        assert_eq!(rattle.status, Status::Fail);
        assert!(rattle.hint.as_deref().unwrap().contains("RATTLE_HOME"));
        let project = find(&items, "project")[0];
        assert_eq!(project.status, Status::Warn);
        assert!(project.hint.as_deref().unwrap().contains("crotalus init"));
    }

    #[cfg(unix)]
    #[test]
    fn tools_and_compiler_found() {
        let d = TempDir::new().unwrap();
        let home = d.path().join("rattle");
        std::fs::create_dir_all(home.join("build")).unwrap();
        script(&home.join("build"), "rattle", "exit 0");
        let e = Environment {
            bazel: script(d.path(), "bazel", "echo 'bazel 9.3.1'"),
            git: script(d.path(), "git", "echo 'git version 2.47.0'"),
            rattle_bin: None,
            rattle_home: Some(home.to_string_lossy().into_owned()),
        };
        let items = diagnose(d.path(), &e);
        let bazel = find(&items, "bazel")[0];
        assert_eq!(bazel.status, Status::Ok);
        assert!(bazel.message.starts_with("bazel 9.3.1"));
        assert!(
            find(&items, "git")[0]
                .message
                .starts_with("git version 2.47.0")
        );
        let rattle = find(&items, "rattle")[0];
        assert_eq!(rattle.status, Status::Ok, "{rattle}");
        assert!(rattle.message.contains("from RATTLE_HOME"));
    }

    #[cfg(unix)]
    #[test]
    fn broken_tool_and_unexecutable_compiler_fail() {
        let d = TempDir::new().unwrap();
        let bin = d.path().join("rattle");
        std::fs::write(&bin, "").unwrap();
        let e = Environment {
            bazel: script(d.path(), "bazel", "echo boom >&2; exit 2"),
            rattle_bin: Some(bin.to_string_lossy().into_owned()),
            // RATTLE_BIN wins over RATTLE_HOME.
            rattle_home: Some("/nonexistent".into()),
            ..env()
        };
        let items = diagnose(d.path(), &e);
        let bazel = find(&items, "bazel")[0];
        assert_eq!(bazel.status, Status::Fail);
        assert!(bazel.message.contains("boom"), "{bazel}");
        let rattle = find(&items, "rattle")[0];
        assert_eq!(rattle.status, Status::Fail);
        assert!(rattle.message.contains("not executable"), "{rattle}");
        assert!(rattle.message.contains("from RATTLE_BIN"), "{rattle}");
    }

    #[test]
    fn missing_compiler_under_home_suggests_bootstrap() {
        let d = TempDir::new().unwrap();
        let e = Environment {
            rattle_home: Some(d.path().join("rattle").to_string_lossy().into_owned()),
            ..env()
        };
        let items = diagnose(d.path(), &e);
        let rattle = find(&items, "rattle")[0];
        assert_eq!(rattle.status, Status::Fail);
        assert!(rattle.message.contains("does not exist"));
        assert!(rattle.hint.as_deref().unwrap().contains("./bootstrap.sh"));
    }

    #[test]
    fn invalid_manifest_fails() {
        let d = TempDir::new().unwrap();
        std::fs::write(d.path().join(MANIFEST), "[package\n").unwrap();
        let items = diagnose(d.path(), &env());
        assert_eq!(find(&items, "manifest")[0].status, Status::Fail);
    }

    #[test]
    fn item_display() {
        let i = Item::warn("lockfile", "Rattle.lock is missing").hint("run `crotalus sync`");
        assert_eq!(
            i.to_string(),
            "[warn] lockfile: Rattle.lock is missing\n       hint: run `crotalus sync`"
        );
    }
}
