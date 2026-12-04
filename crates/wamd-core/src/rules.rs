//! Cleanup rules for app, browser, developer-tool and Windows caches.
//!
//! The rule files in `rules/windows` and their English texts come from MangoDisk
//! (https://github.com/harry0703/MangoDisk, GPL-3.0-only), which documents and verifies each one.
//! This module reads the same schema (version 3) and applies it with this app's own checks:
//! a rule only appears when what it cleans exists on this PC, each root must pass
//! [`Boundary`](crate::delete::Boundary), and nothing is removed while the owning app runs.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};

use crate::delete::{Boundary, EntryInfo, Outcome, delete_matching, walk_files};
use crate::inventory::{Facts, executable_available, which_running};
use crate::util::{env_path, now_unix, system_root, user_temp};

mod generated {
    include!(concat!(env!("OUT_DIR"), "/rules_gen.rs"));
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub id: String,
    pub schema_version: u32,
    pub rule_version: u32,
    pub platform: String,
    pub category: String,
    pub risk: String,
    pub default_selected: bool,
    #[serde(default)]
    pub recommended_selected: Option<bool>,
    #[serde(default)]
    pub required_stopped_processes: Vec<String>,
    pub applicability: Vec<Probe>,
    pub roots: Vec<Root>,
    pub matcher: Matcher,
    pub execution: Execution,
    pub verification: Verification,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Probe {
    AnyRootExists,
    PathExists { template: String },
    ApplicationInstalled { identifiers: Vec<String> },
    ExecutableAvailable { names: Vec<String> },
    ApplicationVersion { identifier: String, minimum: Option<String>, maximum_exclusive: Option<String> },
    SystemVersion { minimum: Option<String>, maximum_exclusive: Option<String> },
    FileSystemIn { values: Vec<String> },
    CapabilityAvailable { values: Vec<String> },
    ProcessRunning { values: Vec<String> },
    AnyOf { items: Vec<Probe> },
    AllOf { items: Vec<Probe> },
    Not { item: Box<Probe> },
}

#[derive(Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RootKind {
    #[default]
    Static,
    ChildDirectories,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Root {
    pub template: String,
    #[serde(default)]
    pub kind: RootKind,
    #[serde(default)]
    pub child_names: Vec<String>,
    #[serde(default)]
    pub child_prefixes: Vec<String>,
    #[serde(default)]
    pub include_all_children: bool,
    #[serde(default)]
    pub suffixes: Vec<String>,
    #[serde(default)]
    pub verified_rebuildable: bool,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Matcher {
    All,
    NameEquals { values: Vec<String> },
    NameGlob { values: Vec<String> },
    ExtensionIn { values: Vec<String> },
    PathSegmentIn { values: Vec<String> },
    OlderThan { days: u64 },
    LargerThan { bytes: u64 },
    SmallerThan { bytes: u64 },
    MaxDepth { depth: usize },
    AllOf { items: Vec<Matcher> },
    AnyOf { items: Vec<Matcher> },
    Not { item: Box<Matcher> },
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Execution {
    DeleteMatchingContents { requires_app_close: bool },
    /// Treated like DeleteMatchingContents: the root folder itself is always kept.
    DeleteWholeRoot { requires_app_close: bool },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verification {
    pub lifecycle: String,
    pub evidence: String,
    pub verified_at: String,
    pub verified_platform: String,
    #[serde(default)]
    pub references: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RuleText {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub impact: String,
}

const PARTIAL_DOWNLOADS: &str = "system.stale-partial-downloads";

/// Every valid rule, parsed once.
pub fn catalog() -> &'static [Rule] {
    static CATALOG: OnceLock<Vec<Rule>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        generated::RULE_FILES
            .iter()
            .filter_map(|(name, src)| match toml::from_str::<Rule>(src) {
                Ok(rule) => match validate(&rule) {
                    Ok(()) => Some(rule),
                    Err(e) => {
                        eprintln!("rule {name} skipped: {e}");
                        None
                    }
                },
                Err(e) => {
                    eprintln!("rule {name} not readable: {e}");
                    None
                }
            })
            .collect()
    })
}

pub fn texts() -> &'static HashMap<String, RuleText> {
    static TEXTS: OnceLock<HashMap<String, RuleText>> = OnceLock::new();
    TEXTS.get_or_init(|| serde_json::from_str(include_str!("../rules/texts.en.json")).unwrap_or_default())
}

pub fn text(id: &str) -> RuleText {
    texts().get(id).cloned().unwrap_or_else(|| RuleText { name: id.to_string(), description: String::new(), impact: String::new() })
}

pub fn category_label(cat: &str) -> &'static str {
    match cat {
        "system" => "Windows and temporary files",
        "browser" => "Web browsers",
        "application" => "Apps",
        "development" => "Developer tools",
        "ai" => "AI tools",
        "container" => "Containers",
        _ => "Other",
    }
}

fn validate(rule: &Rule) -> Result<(), String> {
    if rule.schema_version != 3 || rule.platform != "windows" {
        return Err("not a Windows schema-3 rule".into());
    }
    if !matches!(rule.verification.lifecycle.as_str(), "verified" | "stable") {
        return Err(format!("lifecycle {}", rule.verification.lifecycle));
    }
    if rule.default_selected && rule.risk != "safe" {
        return Err("only safe rules may be preselected".into());
    }
    if !matches!(rule.risk.as_str(), "safe" | "recoverable") {
        return Err(format!("risk {} is not handled", rule.risk));
    }
    if rule.roots.is_empty() || rule.applicability.is_empty() {
        return Err("no roots or no applicability".into());
    }
    for r in &rule.roots {
        resolve_template(&r.template).ok_or_else(|| format!("bad root {}", r.template))?;
        if r.kind == RootKind::ChildDirectories && r.suffixes.is_empty() {
            return Err("child directories without suffixes".into());
        }
        for s in r.suffixes.iter().chain(&r.child_names).chain(&r.child_prefixes) {
            if s.split(['/', '\\']).any(|p| p == ".." || p == ".") || s.contains(':') {
                return Err(format!("unsafe name {s}"));
            }
        }
    }
    Ok(())
}

/// Turns "${local_app_data}/Google/Chrome" into a real path. Only the documented variables work.
pub fn resolve_template(t: &str) -> Option<PathBuf> {
    let rest = t.strip_prefix("${")?;
    let (var, tail) = rest.split_once('}')?;
    let base = match var {
        "home" => env_path("USERPROFILE")?,
        "temp" => user_temp(),
        "system_root" => system_root(),
        "local_app_data" => env_path("LOCALAPPDATA")?,
        "roaming_app_data" => env_path("APPDATA")?,
        "program_files" => env_path("ProgramFiles")?,
        "program_data" => env_path("ProgramData")?,
        _ => return None,
    };
    let mut p = base;
    for part in tail.split('/').filter(|s| !s.is_empty()) {
        if part == ".." || part == "." || part.contains(['\\', ':']) {
            return None;
        }
        p.push(part);
    }
    Some(p)
}

fn is_real_dir(p: &std::path::Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
}

/// The existing folders a rule covers on this PC.
pub fn expand_roots(rule: &Rule) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for r in &rule.roots {
        let Some(base) = resolve_template(&r.template) else { continue };
        match r.kind {
            RootKind::Static => {
                if is_real_dir(&base) {
                    out.push(base);
                }
            }
            RootKind::ChildDirectories => {
                let Ok(entries) = crate::scan::read_dir(&base) else { continue };
                for e in entries {
                    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT};
                    if e.attrs & FILE_ATTRIBUTE_DIRECTORY == 0 || e.attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                        continue;
                    }
                    let lower = e.name.to_lowercase();
                    let wanted = r.include_all_children
                        || r.child_names.iter().any(|n| n.to_lowercase() == lower)
                        || r.child_prefixes.iter().any(|p| lower.starts_with(&p.to_lowercase()));
                    if !wanted {
                        continue;
                    }
                    for s in &r.suffixes {
                        let mut p = base.join(&e.name);
                        for part in s.split(['/', '\\']).filter(|x| !x.is_empty()) {
                            p.push(part);
                        }
                        if is_real_dir(&p) {
                            out.push(p);
                        }
                    }
                }
            }
        }
    }
    out.sort();
    out.dedup();
    // A root inside another root would be counted twice.
    let copy = out.clone();
    out.retain(|p| !copy.iter().any(|q| q != p && p.starts_with(q)));
    out
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Fact {
    Yes,
    No,
    Unknown,
}

fn any(it: impl Iterator<Item = Fact>) -> Fact {
    let mut unknown = false;
    for f in it {
        match f {
            Fact::Yes => return Fact::Yes,
            Fact::Unknown => unknown = true,
            Fact::No => {}
        }
    }
    if unknown { Fact::Unknown } else { Fact::No }
}

fn all(it: impl Iterator<Item = Fact>) -> Fact {
    let mut unknown = false;
    for f in it {
        match f {
            Fact::No => return Fact::No,
            Fact::Unknown => unknown = true,
            Fact::Yes => {}
        }
    }
    if unknown { Fact::Unknown } else { Fact::Yes }
}

fn probe(p: &Probe, roots: &[PathBuf], facts: &Facts) -> Fact {
    let yes = |b: bool| if b { Fact::Yes } else { Fact::No };
    match p {
        Probe::AnyRootExists => yes(!roots.is_empty()),
        Probe::PathExists { template } => yes(resolve_template(template).is_some_and(|p| p.exists())),
        Probe::ApplicationInstalled { identifiers } => yes(facts.has_app(identifiers)),
        Probe::ExecutableAvailable { names } => yes(names.iter().any(|n| executable_available(n))),
        Probe::ProcessRunning { values } => {
            yes(values.iter().any(|v| facts.running.contains(&v.to_lowercase())))
        }
        Probe::ApplicationVersion { .. }
        | Probe::SystemVersion { .. }
        | Probe::FileSystemIn { .. }
        | Probe::CapabilityAvailable { .. } => Fact::Unknown,
        Probe::AnyOf { items } => any(items.iter().map(|i| probe(i, roots, facts))),
        Probe::AllOf { items } => all(items.iter().map(|i| probe(i, roots, facts))),
        Probe::Not { item } => match probe(item, roots, facts) {
            Fact::Yes => Fact::No,
            Fact::No => Fact::Yes,
            Fact::Unknown => Fact::Unknown,
        },
    }
}

/// True when the rule fits this PC (its folders exist and its checks do not rule it out).
pub fn applies(rule: &Rule, roots: &[PathBuf], facts: &Facts) -> bool {
    !roots.is_empty() && all(rule.applicability.iter().map(|p| probe(p, roots, facts))) != Fact::No
}

fn glob(pattern: &str, name: &str) -> bool {
    fn go(p: &[char], n: &[char]) -> bool {
        match (p.first(), n.first()) {
            (None, None) => true,
            (Some('*'), _) => go(&p[1..], n) || (!n.is_empty() && go(p, &n[1..])),
            (Some('?'), Some(_)) => go(&p[1..], &n[1..]),
            (Some(a), Some(b)) => a == b && go(&p[1..], &n[1..]),
            _ => false,
        }
    }
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let n: Vec<char> = name.to_lowercase().chars().collect();
    go(&p, &n)
}

pub fn matches(m: &Matcher, e: &EntryInfo, now: i64) -> bool {
    let eq = |a: &str, b: &str| a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase();
    match m {
        Matcher::All => true,
        Matcher::NameEquals { values } => values.iter().any(|v| eq(v, e.name)),
        Matcher::NameGlob { values } => values.iter().any(|v| glob(v, e.name)),
        Matcher::ExtensionIn { values } => {
            let ext = e.name.rsplit_once('.').map(|(_, x)| x).unwrap_or("");
            !ext.is_empty() && values.iter().any(|v| eq(v.trim_start_matches('.'), ext))
        }
        Matcher::PathSegmentIn { values } => e.dirs.iter().any(|d| values.iter().any(|v| eq(v, d))),
        Matcher::OlderThan { days } => e.modified > 0 && e.modified < now - (*days as i64) * 86_400,
        Matcher::LargerThan { bytes } => e.size > *bytes,
        Matcher::SmallerThan { bytes } => e.size < *bytes,
        Matcher::MaxDepth { depth } => e.dirs.len() < *depth,
        Matcher::AllOf { items } => items.iter().all(|i| matches(i, e, now)),
        Matcher::AnyOf { items } => items.iter().any(|i| matches(i, e, now)),
        Matcher::Not { item } => !matches(item, e, now),
    }
}

/// Space the rule would free now: (bytes on disk, files).
pub fn measure(rule: &Rule, roots: &[PathBuf]) -> (u64, u64) {
    let now = now_unix();
    let (mut bytes, mut files) = (0u64, 0u64);
    for root in roots {
        walk_files(root, |_, e| {
            if matches(&rule.matcher, e, now) {
                bytes += e.alloc;
                files += 1;
            }
            true
        });
    }
    (bytes, files)
}

pub fn requires_app_close(rule: &Rule) -> bool {
    match rule.execution {
        Execution::DeleteMatchingContents { requires_app_close } | Execution::DeleteWholeRoot { requires_app_close } => {
            requires_app_close
        }
    }
}

/// Running apps that must be closed first ("chrome.exe").
pub fn blocking_processes<'a>(rule: &'a Rule, facts: &Facts) -> Vec<&'a str> {
    if !requires_app_close(rule) {
        return Vec::new();
    }
    which_running(&rule.required_stopped_processes, &facts.running)
}

/// Runs a rule. `expected` is what [`measure`] found; the run stops if there is much more.
pub fn execute(rule: &Rule, expected: u64, cancel: &AtomicBool) -> Outcome {
    let mut total = Outcome::default();
    let limit = expected.saturating_mul(3) / 2 + (64 << 20);
    let now = now_unix();
    let prune = matches!(rule.matcher, Matcher::All);
    for root in expand_roots(rule) {
        let allow_personal = rule.id == PARTIAL_DOWNLOADS;
        let boundary = match Boundary::new(&root, allow_personal) {
            Ok(b) => b,
            Err(e) => {
                total.skipped += 1;
                total.notes.push(format!("Skipped {}: {e}", root.display()));
                continue;
            }
        };
        let left = limit.saturating_sub(total.freed);
        let out = delete_matching(&boundary, &|e| matches(&rule.matcher, e, now), prune, left, cancel);
        total.add(&out);
        if total.stopped.is_some() {
            break;
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_borrowed_rule_parses_and_validates() {
        assert_eq!(catalog().len(), generated::RULE_FILES.len());
        for r in catalog() {
            assert!(texts().contains_key(&r.id), "no text for {}", r.id);
        }
    }

    #[test]
    fn templates() {
        assert!(resolve_template("${local_app_data}/Google/Chrome").is_some());
        assert!(resolve_template("${local_app_data}/../x").is_none());
        assert!(resolve_template("${anything}/x").is_none());
        assert!(resolve_template("C:/Windows").is_none());
    }

    #[test]
    fn matchers() {
        let e = EntryInfo { name: "a.CRDOWNLOAD", dirs: &["x".to_string()], size: 10, alloc: 4096, modified: 100 };
        assert!(matches(&Matcher::ExtensionIn { values: vec!["crdownload".into()] }, &e, 1_000_000));
        assert!(matches(&Matcher::OlderThan { days: 7 }, &e, 1_000_000));
        assert!(!matches(&Matcher::OlderThan { days: 7 }, &e, 200));
        assert!(matches(&Matcher::MaxDepth { depth: 2 }, &e, 0));
        assert!(!matches(&Matcher::MaxDepth { depth: 1 }, &e, 0));
        assert!(glob("thumbcache_*.db", "thumbcache_256.db"));
        assert!(!glob("thumbcache_*.db", "iconcache_256.db"));
    }
}
