//! Proof hygiene: `crotalus check` rejects proved crates whose sources cheat.
//!
//! A crate with `proved = true` promises that every theorem in it is proved. Three things break
//! that promise without the prover noticing, so `crotalus check` looks for them in the crate's `.antt`
//! and `.rt` files:
//!
//! 1. axiom declarations (`axiom name ...`), which assume a statement instead of proving it;
//! 2. vacuous `requires` clauses (`requires { false }`, `requires { 0 = 1 }`, ...), which make a
//!    contract hold for no caller and so prove anything;
//! 3. proof-bypass directives and holes (`#[unproved]`, `#[skip_proof]`, `sorry`, `admit`,
//!    `assume!`, `rattle::assume`, ...).
//!
//! Comments and string literals are blanked out before matching, so mentioning `axiom` or
//! `requires { false }` in prose never trips a check. Unproved crates are exempt.

use anyhow::{Context, Result};
use std::fmt;
use std::path::{Path, PathBuf};

use crate::manifest::MANIFEST;
use crate::resolve::{Resolved, Source};

/// A source language whose files the checks read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    /// AnTT proofs: `--` line comments, nested `{- -}` block comments, `"quoted"` names.
    Antt,
    /// Rattle programs: `//` line comments, nested `/* */` block comments, Rust-style literals.
    Rt,
}

impl Lang {
    /// The language of a file, from its extension.
    pub fn of(path: &Path) -> Option<Lang> {
        match path.extension()?.to_str()? {
            "antt" => Some(Lang::Antt),
            "rt" => Some(Lang::Rt),
            _ => None,
        }
    }

    /// Whether `c` can be part of an identifier (a word, in AnTT's terms).
    pub(crate) fn is_word_char(self, c: char) -> bool {
        match self {
            // AnTT's lexer: anything but white space, `\` and its punctuation is part of a word.
            Lang::Antt => {
                !c.is_whitespace() && c != '\\' && !ANTT_PUNCTUATION.contains(c) && c != '"'
            }
            Lang::Rt => c.is_alphanumeric() || c == '_',
        }
    }
}

/// AnTT's punctuation characters, which end a word.
const ANTT_PUNCTUATION: &str = "(){}:;,.=→λ×⊔?|[]@↦∧∨⊤⊥⟨⟩";

/// `requires` bodies that no caller can satisfy, with white space normalized by [`squash`].
const VACUOUS_REQUIRES: [&str; 13] = [
    "false",
    "0=1",
    "0==1",
    "1=0",
    "1==0",
    "0≡1",
    "1≡0",
    "true=false",
    "false=true",
    "true==false",
    "false==true",
    "!true",
    "not true",
];

/// Attributes that switch a proof off, with white space normalized by [`squash`].
const BYPASS_ATTRIBUTES: [&str; 3] = ["unproved", "skip_proof", "no_proof"];

/// One cheat in one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// The file, relative to the project being checked.
    pub path: PathBuf,
    /// 1-based line number.
    pub line: usize,
    pub reason: String,
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}: {}", self.path.display(), self.line, self.reason)
    }
}

/// Replaces comments and string (and character) literals by spaces, keeping every line break, so
/// line numbers in the result are line numbers in `source`.
pub fn strip(source: &str, lang: Lang) -> String {
    let chars: Vec<char> = source.chars().collect();
    let mut out = String::with_capacity(source.len());
    let mut i = 0;
    while i < chars.len() {
        let end = match lang {
            Lang::Antt => antt_trivia_end(&chars, i),
            Lang::Rt => rt_trivia_end(&chars, i),
        };
        match end {
            Some(end) => {
                for &c in &chars[i..end] {
                    out.push(if c == '\n' { '\n' } else { ' ' });
                }
                i = end;
            }
            None => {
                out.push(chars[i]);
                i += 1;
            }
        }
    }
    out
}

fn starts_with(chars: &[char], i: usize, pat: &str) -> bool {
    (i..)
        .zip(pat.chars())
        .all(|(j, p)| chars.get(j) == Some(&p))
}

/// The end of a nested block comment opened at `i` by `open`, or the end of the text.
fn block_comment_end(chars: &[char], i: usize, open: &str, close: &str) -> usize {
    let mut depth = 0usize;
    let mut j = i;
    while j < chars.len() {
        if starts_with(chars, j, open) {
            depth += 1;
            j += open.len();
        } else if starts_with(chars, j, close) {
            depth -= 1;
            j += close.len();
            if depth == 0 {
                return j;
            }
        } else {
            j += 1;
        }
    }
    chars.len()
}

fn line_end(chars: &[char], i: usize) -> usize {
    chars[i..]
        .iter()
        .position(|&c| c == '\n')
        .map_or(chars.len(), |n| i + n)
}

/// If a comment or quoted name starts at `i` in AnTT, where it ends.
fn antt_trivia_end(chars: &[char], i: usize) -> Option<usize> {
    let prev = i.checked_sub(1).map(|p| chars[p]);
    // As in AnTT's lexer, `--` inside a word (`a--b`) or a projection (`x.--`) is no comment.
    let in_word = prev.is_some_and(|p| Lang::Antt.is_word_char(p));
    let projection = prev == Some('.') && i >= 2 && !chars[i - 2].is_whitespace();
    if starts_with(chars, i, "--") && !in_word && !projection {
        return Some(line_end(chars, i));
    }
    if starts_with(chars, i, "{-") {
        return Some(block_comment_end(chars, i, "{-", "-}"));
    }
    if chars[i] == '"' {
        // A quoted name ends at the next quote, and never runs over a line's end.
        let rest = &chars[i + 1..];
        return Some(match rest.iter().position(|&c| c == '"' || c == '\n') {
            Some(n) if rest[n] == '"' => i + n + 2,
            Some(n) => i + n + 1,
            None => chars.len(),
        });
    }
    None
}

/// If a comment, string or character literal starts at `i` in Rattle, where it ends.
fn rt_trivia_end(chars: &[char], i: usize) -> Option<usize> {
    if starts_with(chars, i, "//") {
        return Some(line_end(chars, i));
    }
    if starts_with(chars, i, "/*") {
        return Some(block_comment_end(chars, i, "/*", "*/"));
    }
    let word_start = i == 0 || !Lang::Rt.is_word_char(chars[i - 1]);
    if word_start && let Some(end) = raw_string_end(chars, i) {
        return Some(end);
    }
    match chars[i] {
        '"' => {
            let mut j = i + 1;
            while j < chars.len() {
                match chars[j] {
                    '\\' => j += 2,
                    '"' => return Some(j + 1),
                    _ => j += 1,
                }
            }
            Some(chars.len())
        }
        '\'' => char_literal_end(chars, i),
        _ => None,
    }
}

/// `r"..."`, `r#"..."#`, `br##"..."##`, `cr"..."` and so on.
fn raw_string_end(chars: &[char], i: usize) -> Option<usize> {
    let mut j = i;
    if matches!(chars.get(j), Some('b' | 'c')) {
        j += 1;
    }
    if chars.get(j) != Some(&'r') {
        return None;
    }
    j += 1;
    let hashes = chars[j..].iter().take_while(|&&c| c == '#').count();
    j += hashes;
    if chars.get(j) != Some(&'"') {
        return None;
    }
    let close: String = std::iter::once('"')
        .chain(std::iter::repeat_n('#', hashes))
        .collect();
    j += 1;
    while j < chars.len() {
        if starts_with(chars, j, &close) {
            return Some(j + close.chars().count());
        }
        j += 1;
    }
    Some(chars.len())
}

/// A character literal (`'a'`, `'\n'`, `'\u{1F980}'`) at `i`, but not a lifetime or label (`'a`).
fn char_literal_end(chars: &[char], i: usize) -> Option<usize> {
    match chars.get(i + 1)? {
        '\\' => {
            // An escape: the literal closes within a few characters, on the same line.
            let rest = chars.get(i + 3..)?;
            rest.iter()
                .take(10)
                .take_while(|&&c| c != '\n')
                .position(|&c| c == '\'')
                .map(|n| i + 3 + n + 1)
        }
        '\n' => None,
        _ => (chars.get(i + 2) == Some(&'\'')).then_some(i + 3),
    }
}

/// Collapses white space, then drops it next to anything that is not alphanumeric, so
/// `{ 0 ==\n 1 }` and `{0==1}` read the same, while `not true` keeps its space.
fn squash(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut out = String::new();
    for (k, w) in words.iter().enumerate() {
        if k > 0 {
            let before = out.chars().next_back().is_some_and(char::is_alphanumeric);
            let after = w.chars().next().is_some_and(char::is_alphanumeric);
            if before && after {
                out.push(' ');
            }
        }
        out.push_str(w);
    }
    out
}

/// A cursor over stripped source text.
struct Scanner<'a> {
    chars: &'a [char],
    lang: Lang,
}

impl Scanner<'_> {
    fn skip_space(&self, mut i: usize) -> usize {
        while self.chars.get(i).is_some_and(|c| c.is_whitespace()) {
            i += 1;
        }
        i
    }

    fn word_at(&self, i: usize) -> Option<(usize, String)> {
        let end = i + self.chars[i..]
            .iter()
            .take_while(|&&c| self.lang.is_word_char(c))
            .count();
        (end > i).then(|| (end, self.chars[i..end].iter().collect()))
    }

    /// The index after the bracket that closes the one at `open`, if any.
    fn matching(&self, open: usize, left: char, right: char) -> Option<usize> {
        let mut depth = 0usize;
        for (j, &c) in self.chars.iter().enumerate().skip(open) {
            if c == left {
                depth += 1;
            } else if c == right {
                depth -= 1;
                if depth == 0 {
                    return Some(j + 1);
                }
            }
        }
        None
    }

    /// What qualifies the word starting at `i`: `Some("")` for none, `Some("rattle")` for
    /// `rattle::word`, and `None` for a field or method (`x.word`).
    fn qualifier(&self, i: usize) -> Option<String> {
        let mut j = i;
        while j > 0 && self.chars[j - 1].is_whitespace() {
            j -= 1;
        }
        if j > 0 && self.chars[j - 1] == '.' {
            return None;
        }
        if j < 2 || self.chars[j - 2..j] != [':', ':'] {
            return Some(String::new());
        }
        let mut k = j - 2;
        while k > 0 && self.chars[k - 1].is_whitespace() {
            k -= 1;
        }
        let end = k;
        while k > 0 && self.lang.is_word_char(self.chars[k - 1]) {
            k -= 1;
        }
        Some(self.chars[k..end].iter().collect())
    }
}

/// Every cheat in one file's text, as `(line, reason)`.
pub fn scan_source(source: &str, lang: Lang) -> Vec<(usize, String)> {
    let stripped: Vec<char> = strip(source, lang).chars().collect();
    let s = Scanner {
        chars: &stripped,
        lang,
    };
    let mut line = 1;
    let mut found = Vec::new();
    let mut i = 0;
    while i < stripped.len() {
        let c = stripped[i];
        if c == '\n' {
            line += 1;
        }
        let word_start = i == 0 || !lang.is_word_char(stripped[i - 1]);
        if c == '#' && (lang == Lang::Rt || word_start) {
            if let Some(reason) = bypass_attribute(&s, i) {
                found.push((line, reason));
            }
        } else if word_start && let Some((end, word)) = s.word_at(i) {
            if let Some(reason) = word_cheat(&s, i, end, &word) {
                found.push((line, reason));
            }
            i = end;
            continue;
        }
        i += 1;
    }
    found
}

/// `#[unproved]`, `#![skip_proof]`, `#[allow(unproved)]` and the like, starting at `i`.
fn bypass_attribute(s: &Scanner<'_>, i: usize) -> Option<String> {
    let mut j = s.skip_space(i + 1);
    if s.chars.get(j) == Some(&'!') {
        j = s.skip_space(j + 1);
    }
    if s.chars.get(j) != Some(&'[') {
        return None;
    }
    let end = s.matching(j, '[', ']')?;
    let body: String = s.chars[j + 1..end - 1].iter().collect();
    let body = squash(&body);
    let bypass = BYPASS_ATTRIBUTES.contains(&body.as_str())
        || body
            .strip_prefix("allow(")
            .and_then(|b| b.strip_suffix(')'))
            .is_some_and(|args| args.split(',').any(|a| a == "unproved"));
    bypass.then(|| format!("proof-bypass directive `#[{body}]` is not allowed in a proved crate"))
}

/// Axioms, vacuous `requires` and proof holes, at the word `word` from `i` to `end`.
fn word_cheat(s: &Scanner<'_>, i: usize, end: usize, word: &str) -> Option<String> {
    match word {
        "axiom" => {
            let next = s.skip_space(end);
            if next == end || s.qualifier(i).is_none() {
                return None;
            }
            let (after, mut name) = s.word_at(next)?;
            // `axiom pub name`: report the name, not the visibility.
            if name == "pub"
                && let Some((_, n)) = s.word_at(s.skip_space(after))
            {
                name = format!("pub {n}");
            }
            Some(format!(
                "axiom declaration `axiom {name}` is not allowed in a proved crate; prove it as a lemma instead"
            ))
        }
        "requires" => {
            let mut j = s.skip_space(end);
            // `requires io { ... }` names the state the clause reads.
            if let Some((after, _)) = s.word_at(j) {
                j = s.skip_space(after);
            }
            if s.chars.get(j) != Some(&'{') {
                return None;
            }
            let close = s.matching(j, '{', '}')?;
            let body: String = s.chars[j + 1..close - 1].iter().collect();
            let body = squash(&body);
            VACUOUS_REQUIRES.contains(&body.as_str()).then(|| {
                format!(
                    "vacuous `requires {{ {body} }}` is not allowed in a proved crate: no caller can satisfy it, so it proves anything"
                )
            })
        }
        "sorry" | "admit" | "assume" | "assume!" => {
            let qualifier = s.qualifier(i)?;
            // In Rattle `assume!` is the word `assume` and a `!`; in AnTT the `!` is in the word.
            let bang = s.lang == Lang::Rt
                && s.chars.get(end) == Some(&'!')
                && s.chars.get(end + 1) != Some(&'=');
            let token = if bang {
                format!("{word}!")
            } else {
                word.to_string()
            };
            let hole = match (qualifier.as_str(), token.as_str()) {
                ("", "sorry" | "admit" | "assume!") => token.clone(),
                ("rattle", "admit" | "assume" | "assume!") => {
                    format!("rattle::{token}")
                }
                _ => return None,
            };
            Some(format!(
                "proof hole `{hole}` is not allowed in a proved crate"
            ))
        }
        _ => None,
    }
}

/// The `.antt` and `.rt` files of the package in `dir`, relative to it and sorted. Hidden
/// directories, `target`, `bazel-*` and nested packages (with their own `Rattle.toml`) are skipped.
pub fn source_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    walk(dir, Path::new(""), &mut out)?;
    out.sort();
    Ok(out)
}

fn walk(abs: &Path, rel: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let entries =
        std::fs::read_dir(abs).with_context(|| format!("cannot list {}", abs.display()))?;
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            let skipped = name.starts_with('.')
                || name == "target"
                || name.starts_with("bazel-")
                || path.join(MANIFEST).exists();
            if !skipped {
                walk(&path, &rel.join(&*name), out)?;
            }
        } else if kind.is_file() && Lang::of(&path).is_some() {
            out.push(rel.join(&*name));
        }
    }
    Ok(())
}

/// Every cheat in the package at `dir`, with paths shown as `shown`/FILE.
pub fn check_package(dir: &Path, shown: &Path) -> Result<Vec<Finding>> {
    let mut findings = Vec::new();
    for rel in source_files(dir)? {
        let Some(lang) = Lang::of(&rel) else { continue };
        let abs = dir.join(&rel);
        let bytes =
            std::fs::read(&abs).with_context(|| format!("cannot read {}", abs.display()))?;
        let text = String::from_utf8_lossy(&bytes);
        let path = shown.join(&rel);
        findings.extend(
            scan_source(&text, lang)
                .into_iter()
                .map(|(line, reason)| Finding {
                    path: path.clone(),
                    line,
                    reason,
                }),
        );
    }
    Ok(findings)
}

/// Every cheat in the proved packages of the project at `dir` that live on disk: the root, and
/// its path dependencies. Unproved packages are exempt.
pub fn check_graph(dir: &Path, resolved: &Resolved) -> Result<Vec<Finding>> {
    let mut findings = Vec::new();
    for p in resolved.packages.values().filter(|p| p.proved) {
        let rel = match &p.source {
            Source::Root => PathBuf::new(),
            Source::Path { rel } => PathBuf::from(rel),
            Source::Git { .. } | Source::Registry { .. } => continue,
        };
        findings.extend(check_package(&dir.join(&rel), &rel)?);
    }
    Ok(findings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reasons(src: &str, lang: Lang) -> Vec<(usize, String)> {
        scan_source(src, lang)
    }

    fn clean(src: &str, lang: Lang) {
        let found = reasons(src, lang);
        assert!(found.is_empty(), "false positive in {src:?}: {found:?}");
    }

    fn flags(src: &str, lang: Lang, want: &str) {
        let found = reasons(src, lang);
        assert!(
            found.iter().any(|(_, r)| r.contains(want)),
            "{src:?} should be flagged with {want:?}, got {found:?}"
        );
    }

    #[test]
    fn strip_keeps_lines_and_blanks_trivia() {
        let rt =
            "a // axiom x\n/* b\n /* nested */ c */ d \"sorry\\\"\" e r#\"admit\"# 'x' '\\n' f\n";
        let s = strip(rt, Lang::Rt);
        assert_eq!(s.lines().count(), rt.lines().count());
        for gone in ["axiom", "sorry", "admit", "nested", "'x'", "\\n"] {
            assert!(!s.contains(gone), "{gone} in {s:?}");
        }
        for kept in ["a", "d", "e", "f"] {
            assert!(s.contains(kept), "{kept} in {s:?}");
        }
        let antt = "x -- axiom y\n{- a {- b -} axiom -} z \"axiom w\" a--b\n";
        let s = strip(antt, Lang::Antt);
        assert_eq!(s.lines().count(), 2);
        assert!(!s.contains("axiom"), "{s:?}");
        assert!(s.contains('z') && s.contains("a--b"), "{s:?}");
    }

    #[test]
    fn lifetimes_are_not_char_literals() {
        let s = strip("fn f<'a>(x: &'a T) -> 't { admit }", Lang::Rt);
        assert!(s.contains("admit"), "{s:?}");
    }

    #[test]
    fn axioms_are_flagged_in_both_languages() {
        flags("axiom foo : Bool\n", Lang::Antt, "`axiom foo`");
        flags("axiom foo(x: u8) -> bool;\n", Lang::Rt, "`axiom foo`");
        flags("axiom pub digit : (n : ℕ)\n", Lang::Rt, "`axiom pub digit`");
        let found = reasons("fn a() {}\n\n  axiom bar : T\n", Lang::Antt);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, 3);
    }

    #[test]
    fn axiom_mentions_are_not_flagged() {
        clean("-- axiom foo : Bool\nx = \"axiom foo\"\n", Lang::Antt);
        clean(
            "// axiom foo\n/* axiom bar */ let s = \"axiom baz\";\n",
            Lang::Rt,
        );
        clean("let axioms = 1; let my_axiom = 2; x.axiom y;", Lang::Rt);
        clean("axiom", Lang::Rt);
    }

    #[test]
    fn vacuous_requires_are_flagged() {
        for body in [
            "false",
            "0 = 1",
            "0 == 1",
            "1 = 0",
            "1 == 0",
            "true = false",
            "false = true",
            "!true",
            "not true",
            "\n   0  ==\n 1\n",
        ] {
            flags(
                &format!("fn f(x: u8)\n  requires {{{body}}}\n{{ }}\n"),
                Lang::Rt,
                "vacuous `requires",
            );
            flags(
                &format!("f : T\n  requires {{ {body} }}\n"),
                Lang::Antt,
                "vacuous `requires",
            );
        }
        flags("requires io { false }", Lang::Rt, "vacuous");
        let found = reasons("\n\nrequires {\n false\n}", Lang::Rt);
        assert_eq!(found[0].0, 3, "reported at `requires`");
    }

    #[test]
    fn honest_requires_are_not_flagged() {
        for src in [
            "requires { x < 10 }",
            "requires { falsey }",
            "requires { 0 = 1 + x }",
            "requires { not trueish }",
            "requires io { length io.old ≡ 0 }",
            "// requires { false }",
            "let s = \"requires { false }\";",
        ] {
            clean(src, Lang::Rt);
        }
        clean("-- requires { false }\n", Lang::Antt);
    }

    #[test]
    fn bypass_directives_are_flagged() {
        for (src, want) in [
            ("#[unproved]\nfn f() {}", "`#[unproved]`"),
            ("#[ allow( unproved ) ]\nfn f() {}", "`#[allow(unproved)]`"),
            ("#[allow(dead_code, unproved)]\nfn f() {}", "allow"),
            ("#![skip_proof]", "`#[skip_proof]`"),
            ("#[no_proof] fn f() {}", "`#[no_proof]`"),
            ("fn f() { sorry }", "`sorry`"),
            ("fn f() { admit }", "`admit`"),
            ("fn f() { assume!(x > 0); }", "`assume!`"),
            ("fn f() { rattle::admit(); }", "`rattle::admit`"),
            ("fn f() { rattle :: assume(x); }", "`rattle::assume`"),
        ] {
            flags(src, Lang::Rt, want);
        }
        flags("lemma : T\nlemma = sorry\n", Lang::Antt, "`sorry`");
        flags("lemma = admit\n", Lang::Antt, "`admit`");
        flags("lemma = assume! x\n", Lang::Antt, "`assume!`");
        flags("#[unproved]\n", Lang::Antt, "`#[unproved]`");
    }

    #[test]
    fn ordinary_words_are_not_holes() {
        for src in [
            "#[inline] #[allow(dead_code)] #[test] fn f() {}",
            "let admitted = 1; let sorry_state = 2;",
            "self.table.admit(x); known::admit(y);",
            "fn f() { assume(x); if assume != y {} }",
            "println!(\"sorry, {reason}\");",
            "// admit this whole file\n/* sorry */",
            "let c = '#'; let d = \"#[unproved]\";",
        ] {
            clean(src, Lang::Rt);
        }
        clean(
            "admit-returns-in_err : T\n-- sorry\nx = \"admit\"\n",
            Lang::Antt,
        );
    }

    #[test]
    fn finding_displays_as_path_line_reason() {
        let f = Finding {
            path: PathBuf::from("src/lib.rt"),
            line: 7,
            reason: "bad".into(),
        };
        assert_eq!(f.to_string(), "src/lib.rt:7: bad");
    }

    #[test]
    fn source_files_skip_generated_and_nested_packages() {
        let d = tempfile::TempDir::new().unwrap();
        let p = d.path();
        for f in [
            "src/lib.rt",
            "proofs/a/b.antt",
            "specs/s.rt",
            "notes.txt",
            "target/x.rt",
            ".crotalus/deps/y/src/lib.rt",
            "bazel-out/z.rt",
            "crates/inner/src/lib.rt",
        ] {
            std::fs::create_dir_all(p.join(f).parent().unwrap()).unwrap();
            std::fs::write(p.join(f), "").unwrap();
        }
        std::fs::write(p.join("crates/inner").join(MANIFEST), "").unwrap();
        let files = source_files(p).unwrap();
        assert_eq!(
            files,
            [
                PathBuf::from("proofs/a/b.antt"),
                PathBuf::from("specs/s.rt"),
                PathBuf::from("src/lib.rt"),
            ]
        );
    }
}
