//! crotalus: a Cargo-like package manager for the Rattle language.

pub mod bazel;
pub mod commands;
pub mod doctor;
pub mod hygiene;
pub mod lockfile;
pub mod manifest;
pub mod registry;
pub mod report;
pub mod resolve;
pub mod unproved;

use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    name = "crotalus",
    version,
    about = "A community package manager for Rattle"
)]
pub struct Cli {
    /// Run in this project directory instead of the current one.
    #[arg(short = 'C', long = "directory", global = true, value_name = "DIR")]
    pub directory: Option<PathBuf>,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Create Rattle.toml, the source layout and Bazel files.
    Init(InitArgs),
    /// Add a dependency, then sync.
    Add(AddArgs),
    /// Resolve dependencies and regenerate Rattle.lock, MODULE.bazel and BUILD.bazel.
    Sync,
    /// Sync, then prove every crate with `bazel build //...`.
    Prove,
    /// Recheck proofs incrementally with `bazel run //:NAME.dev`.
    Dev {
        /// Only check theorems with this prefix.
        #[arg(long)]
        only: Option<String>,
    },
    /// Build without proofs, with `rattle build --unproved`.
    Build(BuildArgs),
    /// Validate the manifest, lockfile, layout, invariants and proof hygiene, offline.
    Check,
    /// Check bazel, git, the Rattle compiler and the project, and say how to fix problems.
    Doctor,
    /// Per-crate trust report: proved status, axioms, vacuous requires, bypasses, transitive verdict.
    Report {
        /// Print machine-readable JSON instead of text.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Args, Debug)]
pub struct InitArgs {
    #[arg(long, conflicts_with = "bin")]
    pub lib: bool,
    #[arg(long)]
    pub bin: bool,
    #[arg(long)]
    pub name: Option<String>,
    /// Path to the Rattle compiler workspace, relative to the project.
    #[arg(long, default_value = "../rattle")]
    pub rattle_path: String,
}

#[derive(Args, Debug)]
pub struct AddArgs {
    pub dep: String,
    #[arg(long, conflicts_with_all = ["git", "version"])]
    pub path: Option<String>,
    #[arg(long, conflicts_with = "version")]
    pub git: Option<String>,
    #[arg(long, requires = "git", conflicts_with_all = ["tag", "branch"])]
    pub rev: Option<String>,
    #[arg(long, requires = "git", conflicts_with = "branch")]
    pub tag: Option<String>,
    #[arg(long, requires = "git")]
    pub branch: Option<String>,
    #[arg(long)]
    pub version: Option<String>,
    /// Registry index (directory or git URL) for a version dependency.
    #[arg(long, requires = "version")]
    pub registry: Option<String>,
    /// Declare the dependency as not proved.
    #[arg(long)]
    pub unproved: bool,
}

#[derive(Args, Debug)]
pub struct BuildArgs {
    /// Required: crotalus only builds without proofs; use `crotalus prove` for proved builds.
    #[arg(long)]
    pub unproved: bool,
    #[arg(long, conflicts_with = "watch")]
    pub incremental: bool,
    #[arg(long)]
    pub watch: bool,
    #[arg(long, value_name = "PATH")]
    pub rattle_bin: Option<PathBuf>,
    /// Where to write the program or library output.
    #[arg(long, value_name = "PATH")]
    pub output: Option<PathBuf>,
    /// Print the command instead of running it.
    #[arg(long)]
    pub dry_run: bool,
}

pub fn run(cli: Cli) -> anyhow::Result<i32> {
    let dir = cli.directory.unwrap_or_else(|| PathBuf::from("."));
    match cli.command {
        Command::Init(a) => commands::init(&dir, &a),
        Command::Add(a) => commands::add(&dir, &a),
        Command::Sync => commands::sync(&dir),
        Command::Prove => commands::prove(&dir),
        Command::Dev { only } => commands::dev(&dir, only.as_deref()),
        Command::Build(a) => commands::build(&dir, &a),
        Command::Check => commands::check(&dir),
        Command::Doctor => commands::doctor(&dir),
        Command::Report { json } => report::run(&dir, json),
    }
}
