# crotalus

[![CI](https://github.com/nuthatch-org/crotalus/actions/workflows/ci.yml/badge.svg)](https://github.com/nuthatch-org/crotalus/actions/workflows/ci.yml)

**A Cargo-like package manager for Rattle: one manifest, a deterministic lockfile, generated Bazel files, and
checks that a crate marked proved really is.**

> **Formerly `shed`.** This project was called `shed` for its first day (2026-12-19). It was renamed to `crotalus` on
> 2026-12-20 because another Rattle package manager launched under the same name ([shedpkg.dev](https://shedpkg.dev)).
> The old `github.com/nuthatch-org/shed` URL redirects here. The manifest and lock file names (`Rattle.toml`,
> `Rattle.lock`) are unchanged; environment variables are now `CROTALUS_*` (was `SHED_*`).

## Install

```sh
cargo install --git https://github.com/nuthatch-org/crotalus
```

## 30-second quickstart

```sh
crotalus init --bin --name hello --rattle-path ../rattle   # or --lib (the default)
cd hello
crotalus add foo --path ../foo     # also: --git URL --rev/--tag/--branch, or --version REQ [--registry INDEX]
crotalus doctor                    # are bazel, git and the Rattle compiler ready? is the project in sync?
crotalus check                     # offline: manifest, lockfile, layout, proved invariant, proof hygiene
crotalus prove                     # crotalus sync, then `bazel build //...`, which checks every proof
crotalus report                    # per-crate trust report: what is proved, what is not, and what could weaken it
```

Other commands:

```sh
crotalus sync                      # resolve, then rewrite Rattle.lock, MODULE.bazel and BUILD.bazel
crotalus dev --only app::math      # bazel run //:NAME.dev -- --only app::math (incremental proof checking)
crotalus build --unproved [--incremental | --watch] [--rattle-bin PATH] [--output PATH] [--dry-run]
crotalus add scratch --path ../scratch --unproved   # only allowed if this crate is proved = false
```

`-C DIR` runs any command in another directory.

## How crotalus fits Rattle

- **Proved builds** use Bazel. A crate is a `rattle_library` or `rattle_binary` (from `@rattle//bazel:rules.bzl`)
  over its `src/`, `specs/`, `lemmas/` and `proofs/` folders; building it checks its AnTT proofs.
- **Unproved builds** use `rattle build --unproved`, which skips every proof and needs no Bazel. Rattle
  gives no guarantees for them.
- Rattle itself has **no manifest and no registry**: a crate is identified by its name alone. crotalus adds
  `Rattle.toml`, `Rattle.lock` and a git-backed community index, and writes the Bazel files that Rattle's
  own `tests/outside` shows.

## Proved vs. unproved crates & anti-cheat checks

Every crate is `proved = true` (the default) or `proved = false`. A proved crate promises that all of its
theorems are proved, and crotalus holds it to that:

- **Transitive invariant.** A proved crate cannot depend, directly or through any number of hops, on an
  unproved one. `crotalus add`, `crotalus sync` and `crotalus check` reject violations and name the whole chain:
  `proved crate `mid` cannot depend on unproved crate `leaf` (dependency chain: app -> mid -> leaf)`.
- **Proof hygiene.** `crotalus check` scans every `.antt` and `.rt` file of the root crate and of its proved
  path dependencies, and reports `path:line: reason` for:
  - axiom declarations: `axiom name ...`;
  - vacuous preconditions that no caller can meet: `requires { false }`, `{ 0 = 1 }`, `{ 1 == 0 }`,
    `{ true = false }`, `{ !true }`, `{ not true }` and similar;
  - proof bypasses and holes: `#[unproved]`, `#[allow(unproved)]`, `#[skip_proof]`, `#[no_proof]`, `sorry`,
    `admit`, `assume!`, `rattle::admit`, `rattle::assume`.

  Comments (`--`, `{- -}` in AnTT; `//`, `/* */` in Rattle) and string literals are ignored, so prose that
  mentions `axiom` is fine. Unproved crates are exempt.
- **Lockfile integrity.** `crotalus check` verifies that `Rattle.lock` exists, parses, and matches the graph that
  `Rattle.toml` resolves to now (packages, versions, sources, commits, checksums, `proved` flags,
  dependencies), and that commits are 40-character hex revisions and checksums are SHA-256 digests. A stale
  or hand-edited lockfile fails with a hint to run `crotalus sync`.

## `crotalus report`: a trust report for the whole graph

`crotalus check` stops you at the first lie. `crotalus report` shows the whole picture instead, and never stops early:
for every crate in the dependency graph it lists

- its declared `proved` flag and where it comes from (root, path, git, registry);
- how many `.rt` and `.antt` files it has and how many `requires` and `ensures` clauses it declares;
- every axiom, vacuous `requires` and proof bypass, with `file:line` (shown for unproved crates too, as information);
- a verdict that looks through the whole transitive graph: `clean`, `dirty` (its own sources cheat), `tainted` (clean
  itself, but it depends on something unproved or dirty), `unverified` (its sources, or a dependency's, are not on
  disk) or `unproved`; and the dependency chain that weakened it.

`crotalus report --json` prints the same thing for machines. The command exits 1 when the root is `dirty` or `tainted`,
so it also works as a CI gate. **What it cannot do:** it reads source text only, so it cannot tell whether a contract says
what you meant or whether a proof checks (only `crotalus prove` does that), and the requires/ensures counts are textual,
not a measure of how much behaviour is specified. Git and registry crates are not fetched in v0.1, so they show up as
`unverified`.

## See it block bad dependencies

`scripts/demo-blocks-bad-deps.sh` builds three tiny crates in a temp directory and shows crotalus refusing an unproved
dependency, an axiom, a vacuous `requires` and a stale lock. It needs no Bazel, no Rattle compiler and no network. This is
its exact output:

```text
== 1. a proved crate cannot depend on an unproved one ==
$ crotalus -C app add leaf --path ../leaf
error: proved crate `app` cannot depend on unproved crate `leaf` (dependency chain: app -> leaf). Either make `leaf` proved, or set `proved = false` on `app` in [package]
(exit 1)

== 2. an axiom hides in a dependency ==
$ crotalus -C app check
error: ../lib/specs/lib.antt:1: axiom declaration `axiom trust_me` is not allowed in a proved crate; prove it as a lemma instead
1 problem(s) found
(exit 1)

== 3. a vacuous requires proves anything ==
$ crotalus -C app check
error: ../lib/src/lib.rt:2: vacuous `requires { false }` is not allowed in a proved crate: no caller can satisfy it, so it proves anything
1 problem(s) found
(exit 1)

== 4. the trust report ==
$ crotalus -C app report
crotalus report: app 0.1.0 (proved)
verdict: TAINTED

app 0.1.0 [root]  TAINTED
  declared proved; 1 .rt and 0 .antt files; 0 requires, 0 ensures
  depends on `lib`, which has axioms, vacuous requires or proof bypasses (chain: app -> lib)

lib 0.1.0 [path+../lib]  DIRTY
  declared proved; 1 .rt and 1 .antt files; 1 requires, 0 ensures
  ../lib/src/lib.rt:2: vacuous `requires { false }` is not allowed in a proved crate: no caller can satisfy it, so it proves anything

limits:
  - reads source text only: it cannot tell whether a contract says what you meant, nor whether a proof checks (only `crotalus prove` does that)
  - counts of requires/ensures are textual, not a measure of how much behaviour is specified
  - git and registry crates are not fetched, so their sources are reported as unverified
(exit 1)

== 5. a dependency changed after it was locked ==
$ crotalus -C app check
error: lockfile: `lib` has checksum da116839bf0e4957f65487c6ca833f4ddb0366128857f766d344fe1884fd2ebf, but the resolved crate's checksum is d54ab16a905b47db04d82c729a384b7620debba5bf37c14adf79216a4aa2a124
error: lockfile: Rattle.lock is out of date or was edited by hand; run `crotalus sync` to regenerate it
2 problem(s) found
(exit 1)
```

## How crotalus compares to other Rattle package managers

Checked on 2026-12-20 by reading each project's own site and README (and, where a command is listed, its docs). `?` means
we did not verify it. We have not run any of the other tools, so a blank in their column is "not documented", not "does not
work". The ecosystem is days old and all of these move fast; corrections are welcome as issues.

| tool | maturity (as documented) | license | registry | lockfile |
|---|---|---|---|---|
| **crotalus** | v0.1, tested (CI green, 65 tests plus a real-compiler e2e script) | MIT OR Apache-2.0 | git/directory index format; no hosted registry, does not fetch sources yet | `Rattle.lock`: sorted, byte-identical on repeat, SHA-256 checksums, commits pinned |
| [Shed](https://shedpkg.dev) (Stack Builders / Justin Leitgeb) | pilot; CLI lives in the Cascabel repo; catalog of 10 libraries | Apache-2.0 (the `jsl/cascabel` repo, per GitHub) | catalog site; docs say fetching from a public registry is "outside this pilot" | `Shed.lock`, `sync --locked`, `pack` for offline replay |
| [rattlebell](https://rattlebell.com) (`bell`) | alpha, no release yet; its repo holds no CLI source yet | mostly Apache-2.0 (its README) | yes, planned/hosted at rattlebell.com; 72-hour install delay by default | lockfile with tarball SHA-256, frozen in CI (per its site) |
| [maraca](https://maraca.dev) | live registry and installer; 85 seeds listed when we looked | Apache-2.0 | **yes, live** (maraca.dev, `maraca publish`) | ? |
| [rattle-pm](https://github.com/Zdgsd/rattle-pm) | v0 prototype | Apache-2.0 | none (git-first, "registry later") | `rattle.lock` with revision and canonical package-tree SHA-256 |
| [snekpm](https://github.com/snekpm/snekpm) | early; "not tried with a real proof-checked build yet" (its README) | Apache-2.0 | none ("no registry yet") | `snekpm.lock`; `update` warns about moved tags |
| [hiss](https://github.com/mikamika06/hiss) | v0.1.1 released binary | Apache-2.0 | ? | ? |
| [scales](https://github.com/adamm285-dev/rattle-scales) | new | not stated clearly (GitHub reports NOASSERTION) | ? | `Scales.lock` |

| tool | generates Bazel files | rejects axioms, vacuous `requires`, proof bypasses | proved crate cannot depend on unproved (transitively) | `doctor` | proved build verified against the real compiler | per-dependency trust or contract report |
|---|---|---|---|---|---|---|
| **crotalus** | yes (`MODULE.bazel`, `BUILD.bazel`) | **yes**: `crotalus check` (axioms, vacuous requires, `#[unproved]`, `sorry`, `admit` and more) | **yes**, names the whole chain | **yes** | **yes**: `scripts/e2e-prove.sh` runs init, doctor, check and prove on a real `build/rattle` | **yes**: `crotalus report` (source-text based) |
| Shed (Stack Builders) | yes (lists a Bazel target per package) | ? | ? | ? | documented against a real checkout; we did not run it | yes: "locked" contract snapshots per package; `verify` is a metadata check |
| rattlebell | ? | no: its site says it checks how a package is built, not what its code does | ? | ? | ? | no |
| maraca | no: its own prebuilt toolchain, "no Bazel" | its `shake` prints "0 axioms, 0 holes" and a verification certificate | ? | ? | its own toolchain; we did not run it | verification badges per seed |
| rattle-pm | scaffolds `BUILD.bazel` | no: `proved` is a declaration; `check` runs the prebuilt AnTT and records receipts | ? | ? | ? | `proof-status` table, with a caveat that it is not verification |
| snekpm | yes (`MODULE.bazel`, `snekpm.bzl`) | partly: `audit` refuses unproved, foreign, axiom and unknown unless allowed by policy | ? | ? | no, by its own admission | yes: `snekpm audit` |
| hiss | no, runs the compiler steps directly | ? | ? | **yes** | yes, per its README: 19 of 19 checks on 2026-12-18 (author's claim, not re-run by us) | prints PROVED only after the verdict step passed |
| scales | ? | its README describes zero-axiom closure and spec audits; we did not verify them | ? | ? | ? | `scales audit` |

Where others are ahead today: **maraca has a live registry and a toolchain installer; crotalus has neither.** Shed's
per-package reviewed contract snapshots and web catalog are further along than our textual report, and rattlebell's
registry-side security defaults (delay, tarball digests, no install scripts) are a design we do not have. What crotalus
does that we could not find documented elsewhere: it *enforces* proof hygiene across the transitive graph, verifies lock
integrity against the live source tree, ships a `doctor`, and has an end-to-end proved build against the real compiler
in the repo. Not in the table: [rattle-index](https://github.com/safdafang/rattle-index) is a link index, not a package
manager.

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

crotalus picks the highest non-yanked version that matches, preferring the one already locked, and resolves `deps`
from the same index. The index comes from a dependency's `registry`, else `$CROTALUS_REGISTRY`, else
`[registry] index`. Git indexes are cloned into `$CROTALUS_HOME/registry` (default `~/.crotalus/registry`).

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
with_tests = true         # `crotalus prove` also builds //:NAME.tests
proves_on_build = true
```

A dependency's `proved` comes from its own `Rattle.toml` (path), the index (registry), or the entry itself
(git, default `true`); a declaration that disagrees is an error.

## `Rattle.lock`

Packages are sorted by name, so repeated `crotalus sync` runs are byte-identical. Each entry records `name`,
`version`, `source` (`path+REL`, `git+URL#COMMIT` or `registry+INDEX`), `commit` and `reference` for git and
registry crates, `checksum`, `proved` and `dependencies`. A path crate's checksum is the SHA-256 of its
`Rattle.toml`, `src/`, `specs/`, `lemmas/` and `proofs/`; a git crate's hashes `git+URL#COMMIT`; a registry
crate's comes from the index. A `tag` or `branch` is resolved once with `git ls-remote`, then kept from the lock.

## Generated Bazel files

`crotalus init` writes `Rattle.toml`, `src/lib.rt` or `src/main.rt`, `specs/`, `proofs/`, `lemmas/`, `.gitignore`,
`.bazelversion` (`9.3.1`), `.bazelrc` (importing `user.bazelrc` from the Rattle workspace), `MODULE.bazel` and
`BUILD.bazel`. `MODULE.bazel` depends on `rattle` and on each resolved crate, with a `local_path_override` or
`git_override`; `BUILD.bazel` passes `deps`, `proved`, `crate_edition` and the `[build]` attributes. Both are
rewritten by `crotalus sync`; do not edit them.

## Environment

| variable            | effect                                                                 |
|---------------------|------------------------------------------------------------------------|
| `CROTALUS_BAZEL`    | the `bazel` program (default `bazel`)                                  |
| `RATTLE_BIN`        | the Rattle compiler for `crotalus build --unproved`                    |
| `RATTLE_HOME`       | a Rattle checkout; its `build/rattle` is used if `RATTLE_BIN` is unset |
| `CROTALUS_REGISTRY` | default registry index                                                 |
| `CROTALUS_HOME`     | cache directory for git registries (default `~/.crotalus`)             |

`crotalus build --unproved` looks for the compiler in `--rattle-bin`, `RATTLE_BIN`, `RATTLE_HOME/build/rattle`,
then `[package].rattle` + `build/rattle`. Build the library interfaces first with
`bazel build --output_groups=code //library/{core,os,access,heap,global,alloc,std}` in the Rattle workspace.
Git and registry dependencies must be checked out at `.crotalus/deps/NAME` for unproved builds; crotalus v0.1 does
not fetch sources.

## Development

```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
scripts/demo-blocks-bad-deps.sh   # crotalus refusing bad dependencies, no Bazel needed
scripts/e2e-prove.sh   # end-to-end: init, doctor, check and prove against $RATTLE_HOME (needs build/rattle)
```

The test suite needs neither `bazel`, `build/rattle` nor the network.

## License

Licensed under either of MIT or Apache-2.0, at your option. See `LICENSE-MIT` and `LICENSE-APACHE`.
