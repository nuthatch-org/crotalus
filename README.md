# shed

[![CI](https://github.com/nuthatch-org/shed/actions/workflows/ci.yml/badge.svg)](https://github.com/nuthatch-org/shed/actions/workflows/ci.yml)

**A Cargo-like package manager for Rattle: one manifest, a deterministic lockfile, generated Bazel files, and
checks that a crate marked proved really is.**

## Install

```sh
cargo install --git https://github.com/nuthatch-org/shed
```

## 30-second quickstart

```sh
shed init --bin --name hello --rattle-path ../rattle   # or --lib (the default)
cd hello
shed add foo --path ../foo     # also: --git URL --rev/--tag/--branch, or --version REQ [--registry INDEX]
shed doctor                    # are bazel, git and the Rattle compiler ready? is the project in sync?
shed check                     # offline: manifest, lockfile, layout, proved invariant, proof hygiene
shed prove                     # shed sync, then `bazel build //...`, which checks every proof
```

Other commands:

```sh
shed sync                      # resolve, then rewrite Rattle.lock, MODULE.bazel and BUILD.bazel
shed dev --only app::math      # bazel run //:NAME.dev -- --only app::math (incremental proof checking)
shed build --unproved [--incremental | --watch] [--rattle-bin PATH] [--output PATH] [--dry-run]
shed add scratch --path ../scratch --unproved   # only allowed if this crate is proved = false
```

`-C DIR` runs any command in another directory.

## How shed fits Rattle

- **Proved builds** use Bazel. A crate is a `rattle_library` or `rattle_binary` (from `@rattle//bazel:rules.bzl`)
  over its `src/`, `specs/`, `lemmas/` and `proofs/` folders; building it checks its AnTT proofs.
- **Unproved builds** use `rattle build --unproved`, which skips every proof and needs no Bazel. Rattle
  gives no guarantees for them.
- Rattle itself has **no manifest and no registry**: a crate is identified by its name alone. shed adds
  `Rattle.toml`, `Rattle.lock` and a git-backed community index, and writes the Bazel files that Rattle's
  own `tests/outside` shows.

## Proved vs. unproved crates & anti-cheat checks

Every crate is `proved = true` (the default) or `proved = false`. A proved crate promises that all of its
theorems are proved, and shed holds it to that:

- **Transitive invariant.** A proved crate cannot depend, directly or through any number of hops, on an
  unproved one. `shed add`, `shed sync` and `shed check` reject violations and name the whole chain:
  `proved crate `mid` cannot depend on unproved crate `leaf` (dependency chain: app -> mid -> leaf)`.
- **Proof hygiene.** `shed check` scans every `.antt` and `.rt` file of the root crate and of its proved
  path dependencies, and reports `path:line: reason` for:
  - axiom declarations: `axiom name ...`;
  - vacuous preconditions that no caller can meet: `requires { false }`, `{ 0 = 1 }`, `{ 1 == 0 }`,
    `{ true = false }`, `{ !true }`, `{ not true }` and similar;
  - proof bypasses and holes: `#[unproved]`, `#[allow(unproved)]`, `#[skip_proof]`, `#[no_proof]`, `sorry`,
    `admit`, `assume!`, `rattle::admit`, `rattle::assume`.

  Comments (`--`, `{- -}` in AnTT; `//`, `/* */` in Rattle) and string literals are ignored, so prose that
  mentions `axiom` is fine. Unproved crates are exempt.
- **Lockfile integrity.** `shed check` verifies that `Rattle.lock` exists, parses, and matches the graph that
  `Rattle.toml` resolves to now (packages, versions, sources, commits, checksums, `proved` flags,
  dependencies), and that commits are 40-character hex revisions and checksums are SHA-256 digests. A stale
  or hand-edited lockfile fails with a hint to run `shed sync`.

## Community registry indexing

A registry is a git repository (or a local directory) with one JSON-lines file per crate, at a prefix-sharded
path:

| name length | path           |
|-------------|----------------|
| 1           | `1/a`          |
| 2           | `2/ab`         |
| 3           | `3/a/abc`      |
| 4 or more   | `ab/cd/abcdef` |

Each line is one published version:

```json
{"name":"baz","vers":"0.1.5","git":"https://example.com/baz.git","rev":"<40-hex commit>","checksum":"<sha256>","proved":true,"deps":[{"name":"abc","req":"^1"}],"yanked":false}
```

shed picks the highest non-yanked version that matches, preferring the one already locked, and resolves `deps`
from the same index. The index comes from a dependency's `registry`, else `$SHED_REGISTRY`, else
`[registry] index`. Git indexes are cloned into `$SHED_HOME/registry` (default `~/.shed/registry`).

## `Rattle.toml`

```toml
[package]
name = "hello"            # letters, digits, underscore
version = "0.1.0"         # semver
edition = "2024"          # optional: 2015, 2018, 2021 or 2024 (becomes `crate_edition`)
proved = true             # default true
rattle = "../rattle"      # the Rattle workspace; or [package.rattle] with path, git + rev, or version
description = "..."       # optional, as are license and repository

[dependencies]
foo = { path = "../foo" }
bar = { git = "https://example.com/bar.git", rev = "<commit>" }   # or tag = "..." / branch = "..."
baz = "0.1.0"                                                      # from the registry
qux = { version = "0.1.0", registry = "../index", proved = true }

[registry]
index = "../index"        # directory or git URL

[build]                   # optional; each maps to the rule attribute of the same name
o3 = true
whole_program = true      # needs o3
threads = 8
proof_megabytes = 6000
fuel = 100000             # not with o3
stack_size = 1048576      # binaries only
with_tests = true         # `shed prove` also builds //:NAME.tests
proves_on_build = true
```

A dependency's `proved` comes from its own `Rattle.toml` (path), the index (registry), or the entry itself
(git, default `true`); a declaration that disagrees is an error.

## `Rattle.lock`

Packages are sorted by name, so repeated `shed sync` runs are byte-identical. Each entry records `name`,
`version`, `source` (`path+REL`, `git+URL#COMMIT` or `registry+INDEX`), `commit` and `reference` for git and
registry crates, `checksum`, `proved` and `dependencies`. A path crate's checksum is the SHA-256 of its
`Rattle.toml`, `src/`, `specs/`, `lemmas/` and `proofs/`; a git crate's hashes `git+URL#COMMIT`; a registry
crate's comes from the index. A `tag` or `branch` is resolved once with `git ls-remote`, then kept from the lock.

## Generated Bazel files

`shed init` writes `Rattle.toml`, `src/lib.rt` or `src/main.rt`, `specs/`, `proofs/`, `lemmas/`, `.gitignore`,
`.bazelversion` (`9.3.1`), `.bazelrc` (importing `user.bazelrc` from the Rattle workspace), `MODULE.bazel` and
`BUILD.bazel`. `MODULE.bazel` depends on `rattle` and on each resolved crate, with a `local_path_override` or
`git_override`; `BUILD.bazel` passes `deps`, `proved`, `crate_edition` and the `[build]` attributes. Both are
rewritten by `shed sync`; do not edit them.

## Environment

| variable        | effect                                                                  |
|-----------------|-------------------------------------------------------------------------|
| `SHED_BAZEL`    | the `bazel` program (default `bazel`)                                   |
| `RATTLE_BIN`    | the Rattle compiler for `shed build --unproved`                         |
| `RATTLE_HOME`   | a Rattle checkout; its `build/rattle` is used if `RATTLE_BIN` is unset  |
| `SHED_REGISTRY` | default registry index                                                  |
| `SHED_HOME`     | cache directory for git registries (default `~/.shed`)                  |

`shed build --unproved` looks for the compiler in `--rattle-bin`, `RATTLE_BIN`, `RATTLE_HOME/build/rattle`,
then `[package].rattle` + `build/rattle`. Build the library interfaces first with
`bazel build --output_groups=code //library/{core,os,access,heap,global,alloc,std}` in the Rattle workspace.
Git and registry dependencies must be checked out at `.shed/deps/NAME` for unproved builds; shed v0.1 does
not fetch sources.

## Development

```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
scripts/e2e-prove.sh   # end-to-end: init, doctor, check and prove against $RATTLE_HOME (needs build/rattle)
```

The test suite needs neither `bazel`, `build/rattle` nor the network.

## License

Licensed under either of MIT or Apache-2.0, at your option. See `LICENSE-MIT` and `LICENSE-APACHE`.
