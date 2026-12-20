//! `crotalus report`: what each crate in the graph does and does not vouch for.
//!
//! The report reads the same sources as `crotalus check`, but never stops at the first problem: it lists, for
//! every crate, its declared `proved` flag, how many contracts it declares, which axioms, vacuous
//! `requires` and proof bypasses it contains, and a verdict that takes its transitive dependencies into
//! account. It reads text, not meaning: it cannot tell whether a contract says what you intended.

use anyhow::Result;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

use crate::hygiene::{self, Finding, Lang};
use crate::lockfile::Lock;
use crate::manifest::Manifest;
use crate::resolve::{self, ResolvedPackage, Source};

/// What a finding is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Axiom,
    VacuousRequires,
    Bypass,
}

impl Kind {
    pub fn of(finding: &Finding) -> Kind {
        if finding.reason.starts_with("axiom declaration") {
            Kind::Axiom
        } else if finding.reason.starts_with("vacuous") {
            Kind::VacuousRequires
        } else {
            Kind::Bypass
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Axiom => "axiom",
            Kind::VacuousRequires => "vacuous-requires",
            Kind::Bypass => "proof-bypass",
        }
    }
}

/// The verdict on one crate, worst first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    /// Declared `proved = false`: Rattle gives no guarantees for it.
    Unproved,
    /// Declared proved, but its own sources hold axioms, vacuous requires or bypasses.
    Dirty,
    /// Declared proved and clean itself, but something it depends on is unproved or dirty.
    Tainted,
    /// Nothing wrong was found, but some source (its own or a dependency's) is not on disk.
    Unverified,
    /// Declared proved; its sources and all its transitive dependencies are clean.
    Clean,
}

impl Verdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Unproved => "unproved",
            Verdict::Dirty => "dirty",
            Verdict::Tainted => "tainted",
            Verdict::Unverified => "unverified",
            Verdict::Clean => "clean",
        }
    }
}

/// The scan of one crate's sources.
#[derive(Debug, Default, Clone)]
pub struct Scan {
    pub rattle_files: usize,
    pub antt_files: usize,
    pub requires: usize,
    pub ensures: usize,
    pub findings: Vec<Finding>,
}

/// How many times the words `requires` and `ensures` appear outside comments and strings.
pub fn count_contracts(source: &str, lang: Lang) -> (usize, usize) {
    let stripped = hygiene::strip(source, lang);
    let (mut requires, mut ensures) = (0, 0);
    for word in stripped.split(|c: char| !lang.is_word_char(c)) {
        match word {
            "requires" => requires += 1,
            "ensures" => ensures += 1,
            _ => {}
        }
    }
    (requires, ensures)
}

/// Scans the package in `dir`, showing paths as `shown`/FILE.
pub fn scan_package(dir: &Path, shown: &Path) -> Result<Scan> {
    let mut scan = Scan::default();
    for rel in hygiene::source_files(dir)? {
        let Some(lang) = Lang::of(&rel) else { continue };
        match lang {
            Lang::Rt => scan.rattle_files += 1,
            Lang::Antt => scan.antt_files += 1,
        }
        let bytes = std::fs::read(dir.join(&rel))?;
        let text = String::from_utf8_lossy(&bytes);
        let (r, e) = count_contracts(&text, lang);
        scan.requires += r;
        scan.ensures += e;
        let path = shown.join(&rel);
        scan.findings
            .extend(
                hygiene::scan_source(&text, lang)
                    .into_iter()
                    .map(|(line, reason)| Finding {
                        path: path.clone(),
                        line,
                        reason,
                    }),
            );
    }
    Ok(scan)
}

/// One dependency that weakens a crate's verdict, and how to reach it.
#[derive(Debug, Clone)]
pub struct Offender {
    pub name: String,
    pub why: Verdict,
    pub chain: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct PackageReport {
    pub name: String,
    pub version: String,
    pub source: String,
    pub proved: bool,
    /// Whether the sources are on disk (the root and path dependencies).
    pub scanned: bool,
    pub scan: Scan,
    pub verdict: Verdict,
    /// Every crate it depends on, directly or not.
    pub transitive: Vec<String>,
    /// Dependencies that are unproved, dirty or not on disk.
    pub offenders: Vec<Offender>,
}

#[derive(Debug, Clone)]
pub struct Report {
    pub root: String,
    pub packages: Vec<PackageReport>,
}

impl Report {
    pub fn root(&self) -> &PackageReport {
        self.packages
            .iter()
            .find(|p| p.name == self.root)
            .expect("the root is in the report")
    }

    /// `crotalus report` fails when the root is dirty or tainted, as `crotalus check` would.
    pub fn exit_code(&self) -> i32 {
        match self.root().verdict {
            Verdict::Dirty | Verdict::Tainted => 1,
            _ => 0,
        }
    }
}

fn source_label(p: &ResolvedPackage) -> String {
    match &p.source {
        Source::Root => "root".to_string(),
        other => other.lock_string().unwrap_or_else(|| "unknown".into()),
    }
}

/// Builds the report for the project in `dir`.
pub fn build(dir: &Path, manifest: &Manifest) -> Result<Report> {
    let lock = Lock::load(dir).ok().flatten();
    let resolved = resolve::resolve_graph(dir, manifest, lock.as_ref())?;

    let mut own: BTreeMap<&str, (bool, Scan)> = BTreeMap::new();
    for p in resolved.packages.values() {
        let rel: Option<PathBuf> = match &p.source {
            Source::Root => Some(PathBuf::new()),
            Source::Path { rel } => Some(PathBuf::from(rel)),
            Source::Git { .. } | Source::Registry { .. } => None,
        };
        let entry = match rel {
            Some(rel) => (true, scan_package(&dir.join(&rel), &rel)?),
            None => (false, Scan::default()),
        };
        own.insert(p.name.as_str(), entry);
    }
    let own_verdict = |name: &str| -> Verdict {
        let p = &resolved.packages[name];
        let (scanned, scan) = &own[name];
        if !p.proved {
            Verdict::Unproved
        } else if !scan.findings.is_empty() {
            Verdict::Dirty
        } else if !scanned {
            Verdict::Unverified
        } else {
            Verdict::Clean
        }
    };

    let mut packages = Vec::new();
    for p in resolved.packages.values() {
        // Breadth-first over the dependencies, remembering the shortest chain to each.
        let mut chains: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut queue = VecDeque::from([vec![p.name.clone()]]);
        let mut seen = BTreeSet::from([p.name.clone()]);
        while let Some(chain) = queue.pop_front() {
            let last = chain.last().expect("non-empty");
            for d in &resolved.packages[last.as_str()].deps {
                if resolved.packages.contains_key(d.as_str()) && seen.insert(d.clone()) {
                    let mut next = chain.clone();
                    next.push(d.clone());
                    chains.insert(d.clone(), next.clone());
                    queue.push_back(next);
                }
            }
        }
        let own_v = own_verdict(&p.name);
        let mut offenders = Vec::new();
        for (dep, chain) in &chains {
            let v = own_verdict(dep);
            if matches!(v, Verdict::Unproved | Verdict::Dirty | Verdict::Unverified) {
                offenders.push(Offender {
                    name: dep.clone(),
                    why: v,
                    chain: chain.clone(),
                });
            }
        }
        let verdict = match own_v {
            Verdict::Unproved | Verdict::Dirty => own_v,
            _ => {
                let worst = offenders.iter().map(|o| o.why).min();
                match worst {
                    Some(Verdict::Unproved | Verdict::Dirty) => Verdict::Tainted,
                    Some(_) => Verdict::Unverified,
                    None => own_v,
                }
            }
        };
        let (scanned, scan) = own[p.name.as_str()].clone();
        packages.push(PackageReport {
            name: p.name.clone(),
            version: p.version.clone(),
            source: source_label(p),
            proved: p.proved,
            scanned,
            scan,
            verdict,
            transitive: chains.keys().cloned().collect(),
            offenders,
        });
    }
    Ok(Report {
        root: resolved.root.clone(),
        packages,
    })
}

/// What the report cannot tell you.
pub const LIMITS: [&str; 3] = [
    "reads source text only: it cannot tell whether a contract says what you meant, nor whether a proof checks (only `crotalus prove` does that)",
    "counts of requires/ensures are textual, not a measure of how much behaviour is specified",
    "git and registry crates are not fetched, so their sources are reported as unverified",
];

pub fn to_json(report: &Report) -> Value {
    let packages: Vec<Value> = report
        .packages
        .iter()
        .map(|p| {
            let findings: Vec<Value> = p
                .scan
                .findings
                .iter()
                .map(|f| {
                    json!({
                        "file": f.path.display().to_string(),
                        "line": f.line,
                        "kind": Kind::of(f).as_str(),
                        "reason": f.reason,
                        "enforced": p.proved,
                    })
                })
                .collect();
            let count = |k: Kind| p.scan.findings.iter().filter(|f| Kind::of(f) == k).count();
            let offenders: Vec<Value> = p
                .offenders
                .iter()
                .map(|o| json!({"name": o.name, "why": o.why.as_str(), "chain": o.chain}))
                .collect();
            json!({
                "name": p.name,
                "version": p.version,
                "source": p.source,
                "declared_proved": p.proved,
                "sources_on_disk": p.scanned,
                "verdict": p.verdict.as_str(),
                "files": {"rattle": p.scan.rattle_files, "antt": p.scan.antt_files},
                "contracts": {"requires": p.scan.requires, "ensures": p.scan.ensures},
                "axioms": count(Kind::Axiom),
                "vacuous_requires": count(Kind::VacuousRequires),
                "proof_bypasses": count(Kind::Bypass),
                "findings": findings,
                "transitive_dependencies": p.transitive,
                "weakened_by": offenders,
            })
        })
        .collect();
    json!({
        "root": report.root,
        "verdict": report.root().verdict.as_str(),
        "packages": packages,
        "limits": LIMITS,
    })
}

pub fn to_text(report: &Report) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let root = report.root();
    let _ = writeln!(
        out,
        "crotalus report: {} {} ({})",
        root.name,
        root.version,
        if root.proved { "proved" } else { "unproved" }
    );
    let _ = writeln!(out, "verdict: {}", root.verdict.as_str().to_uppercase());
    for p in &report.packages {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "{} {} [{}]  {}",
            p.name,
            p.version,
            p.source,
            p.verdict.as_str().to_uppercase()
        );
        let declared = if p.proved { "proved" } else { "unproved" };
        if p.scanned {
            let _ = writeln!(
                out,
                "  declared {declared}; {} .rt and {} .antt files; {} requires, {} ensures",
                p.scan.rattle_files, p.scan.antt_files, p.scan.requires, p.scan.ensures
            );
        } else {
            let _ = writeln!(
                out,
                "  declared {declared}; sources not on disk, not scanned (unverified)"
            );
        }
        let note = if p.proved {
            ""
        } else {
            " (informational: unproved crates are not held to these rules)"
        };
        for f in &p.scan.findings {
            let _ = writeln!(out, "  {f}{note}");
        }
        for o in &p.offenders {
            let what = match o.why {
                Verdict::Unproved => "is unproved",
                Verdict::Dirty => "has axioms, vacuous requires or proof bypasses",
                _ => "has sources that are not on disk",
            };
            let _ = writeln!(
                out,
                "  depends on `{}`, which {what} (chain: {})",
                o.name,
                o.chain.join(" -> ")
            );
        }
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "limits:");
    for l in LIMITS {
        let _ = writeln!(out, "  - {l}");
    }
    out
}

pub fn run(dir: &Path, json: bool) -> Result<i32> {
    let manifest = Manifest::load(dir)?;
    let report = build(dir, &manifest)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&to_json(&report))?);
    } else {
        print!("{}", to_text(&report));
    }
    Ok(report.exit_code())
}
