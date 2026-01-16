//! Isolated mutation experiments: change one input, observe whether the build
//! script runs again and whether its emitted directives change.
//!
//! Everything happens in a scratch copy of the package with its own
//! `CARGO_TARGET_DIR`, so the developer's real target directory and source
//! tree are never touched. The output is a *suggestion*; Obverse never edits
//! `build.rs`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const VERIFY_SCHEMA: &str = "obverse.verify/1";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Baseline {
    pub out_dir: Option<String>,
    pub output_digest: String,
    pub output_bytes: u64,
    pub rules: Vec<String>,
    /// The warm rebuild unexpectedly ran the script again: the package is not
    /// stable under its own declared contract.
    pub nondeterministic: bool,
    pub cold_seconds: f64,
    pub warm_seconds: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MutationResult {
    pub subject: String,
    pub scope: String,
    pub mutation: String,
    pub reran: bool,
    pub output_changed: bool,
    pub output_digest: String,
    pub rules_added: Vec<String>,
    pub rules_removed: Vec<String>,
    pub verdict: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VerifySummary {
    pub mutations: u64,
    pub output_changing: u64,
    pub output_neutral: u64,
    pub ignored: u64,
    pub errors: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VerifyReport {
    pub schema: String,
    pub tool: crate::report::ToolInfo,
    pub package: String,
    pub package_dir: String,
    pub baseline: Baseline,
    pub mutations: Vec<MutationResult>,
    pub summary: VerifySummary,
    pub digest: String,
}

#[derive(Clone, Debug)]
pub struct VerifyOptions {
    pub package_dir: PathBuf,
    pub inputs: Vec<PathBuf>,
    pub env: Vec<(String, Option<String>)>,
    /// `auto` | `content` | `touch` | `delete`
    pub mutation: String,
    pub keep: bool,
    pub scratch_root: Option<PathBuf>,
}

struct BuildRun {
    reran: bool,
    out_dir: Option<PathBuf>,
    stderr: String,
    success: bool,
    seconds: f64,
}

fn package_name(dir: &Path) -> String {
    if let Ok(text) = std::fs::read_to_string(dir.join("Cargo.toml")) {
        let mut in_package = false;
        for line in text.lines() {
            let t = line.trim();
            if t.starts_with('[') {
                in_package = t == "[package]";
                continue;
            }
            if in_package {
                if let Some(rest) = t.strip_prefix("name") {
                    if let Some(eq) = rest.find('=') {
                        let value = rest[eq + 1..].trim().trim_matches('"');
                        if !value.is_empty() {
                            return value.to_string();
                        }
                    }
                }
            }
        }
    }
    dir.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "package".to_string())
}

fn cargo_program() -> String {
    std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string())
}

/// Cargo replays `build-script-executed` for *fresh* builds too (it carries
/// the cached env/cfg values), so the message is not a rerun signal. The saved
/// stdout file is only rewritten when the script actually runs, so its mtime is.
fn stamp(path: &Path) -> Option<(u128, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    let nanos = modified
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some((nanos, meta.len()))
}

fn output_file_for(out_dir: &Path) -> Option<PathBuf> {
    crate::directives::locate_output(out_dir.parent()?)
}

fn run_build(
    scratch: &Path,
    name: &str,
    env: &[(String, Option<String>)],
    watch: Option<&Path>,
) -> io::Result<BuildRun> {
    let before = watch.and_then(stamp);
    let started = std::time::Instant::now();
    let mut cmd = Command::new(cargo_program());
    cmd.current_dir(scratch.join("pkg"))
        .arg("build")
        .arg("--offline")
        .arg("--message-format=json-render-diagnostics")
        .env("CARGO_TARGET_DIR", scratch.join("target"))
        .env("CARGO_INCREMENTAL", "0")
        .env("CARGO_TERM_COLOR", "never");
    for (k, v) in env {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        };
    }
    let out = cmd.output()?;
    let seconds = started.elapsed().as_secs_f64();
    let after = watch.and_then(stamp);
    let reran_by_mtime = match (before, after) {
        (Some(b), Some(a)) => a != b,
        (None, Some(_)) => true,
        _ => false,
    };

    let mut out_dir = None;
    for line in out.stdout.split(|b| *b == b'\n') {
        if line.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(line) else {
            continue;
        };
        if value.get("reason").and_then(|r| r.as_str()) == Some("build-script-executed") {
            let id = value
                .get("package_id")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            if matches_package(id, name) {
                out_dir = value
                    .get("out_dir")
                    .and_then(|v| v.as_str())
                    .map(PathBuf::from);
            }
        }
    }

    Ok(BuildRun {
        // `build-script-executed` is replayed for fresh builds, so only the
        // saved-stdout mtime proves the script actually ran.
        reran: reran_by_mtime,
        out_dir,
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        success: out.status.success(),
        seconds,
    })
}

fn matches_package(package_id: &str, name: &str) -> bool {
    // Examples:
    //   "path+file:///p#demo@0.1.0"
    //   "registry+https://github.com/rust-lang/crates.io-index#serde@1.0.0"
    //   "path+file:///p#0.1.0" (no package name)
    match package_id.rsplit_once('#') {
        Some((_, tail)) => {
            let n = tail.split('@').next().unwrap_or(tail);
            n == name || n.is_empty()
        }
        None => true,
    }
}

fn read_output(out_dir: Option<&Path>) -> (Vec<u8>, String) {
    let Some(dir) = out_dir else {
        return (Vec::new(), String::new());
    };
    // `out_dir` is `<build>/<hash>/out`; the saved stdout lives next to it.
    let build_dir = dir.parent().unwrap_or(dir);
    let Some(path) = crate::directives::locate_output(build_dir) else {
        return (Vec::new(), crate::util::sha256_hex(b""));
    };
    match std::fs::read(&path) {
        Ok(bytes) => {
            let digest = crate::util::sha256_hex(&bytes);
            (bytes, digest)
        }
        Err(_) => (Vec::new(), crate::util::sha256_hex(b"")),
    }
}

fn rule_set(bytes: &[u8]) -> BTreeSet<String> {
    crate::directives::parse(bytes)
        .rules
        .iter()
        .map(|r| match r {
            crate::directives::Rule::Path { value, .. } => format!("path:{value}"),
            crate::directives::Rule::Env { value, .. } => format!("env:{value}"),
        })
        .collect()
}

pub fn verify(opts: &VerifyOptions) -> Result<VerifyReport, Box<dyn std::error::Error>> {
    let root = match &opts.scratch_root {
        Some(p) => {
            std::fs::create_dir_all(p)?;
            p.clone()
        }
        None => {
            let p = crate::pipeline::cache_dir().join(format!("verify-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p)?;
            p
        }
    };
    let name = package_name(&opts.package_dir);
    let scratch_pkg = root.join("pkg");
    crate::util::copy_tree(&opts.package_dir, &scratch_pkg, &["target", ".git"])?;

    let cold = run_build(&root, &name, &[], None)?;
    if !cold.success {
        return Err(format!(
            "baseline build failed in the scratch copy; verify needs a buildable package\n{}",
            tail(&cold.stderr, 40)
        )
        .into());
    }
    let (base_bytes, base_digest) = read_output(cold.out_dir.as_deref());
    let base_rules = rule_set(&base_bytes);
    let watch = cold
        .out_dir
        .as_deref()
        .and_then(output_file_for);

    let warm = run_build(&root, &name, &[], watch.as_deref())?;
    let nondeterministic = warm.reran;

    let baseline = Baseline {
        out_dir: cold.out_dir.as_ref().map(|p| p.to_string_lossy().into_owned()),
        output_digest: base_digest.clone(),
        output_bytes: base_bytes.len() as u64,
        rules: base_rules.iter().cloned().collect(),
        nondeterministic,
        cold_seconds: round3(cold.seconds),
        warm_seconds: round3(warm.seconds),
    };

    let mut mutations = Vec::new();

    for input in &opts.inputs {
        let abs = if input.is_absolute() {
            input.clone()
        } else {
            opts.package_dir.join(input)
        };
        let rel = abs
            .strip_prefix(&opts.package_dir)
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|_| abs.clone());
        // Mutate only the scratch copy. The caller's tree is read once, by
        // `copy_tree`, and never written to.
        let target = scratch_pkg.join(&rel);
        let meta = std::fs::metadata(&target).ok();
        let scope = if meta.as_ref().map(|m| m.is_dir()).unwrap_or(false) {
            "directory"
        } else {
            "file"
        };
        let mutation = pick_mutation(&opts.mutation, meta.is_some(), scope);
        let (result, restore) = apply_file_mutation(&target, &mutation, scope);
        let (_result_meta, undo) = match (result, restore) {
            (Ok(r), u) => (r, u),
            (Err(e), _) => {
                mutations.push(MutationResult {
                    subject: rel.to_string_lossy().into_owned(),
                    scope: scope.to_string(),
                    mutation: mutation.clone(),
                    reran: false,
                    output_changed: false,
                    output_digest: base_digest.clone(),
                    rules_added: Vec::new(),
                    rules_removed: Vec::new(),
                    verdict: "error".to_string(),
                    suggestion: None,
                    error: Some(e.to_string()),
                });
                continue;
            }
        };

        let run = run_build(&root, &name, &[], watch.as_deref())?;
        let (bytes, digest) = read_output(run.out_dir.as_deref().or(cold.out_dir.as_deref()));
        undo();
        // Re-establish the warm, up-to-date state before the next experiment.
        let _ = run_build(&root, &name, &[], watch.as_deref())?;

        mutations.push(finish_mutation(
            rel.to_string_lossy().into_owned(),
            scope,
            &mutation,
            &run,
            &base_digest,
            &digest,
            &base_rules,
            &bytes,
        ));
    }

    for (var, value) in &opts.env {
        let env = vec![(var.clone(), value.clone())];
        let run = run_build(&root, &name, &env, watch.as_deref())?;
        let (bytes, digest) = read_output(run.out_dir.as_deref().or(cold.out_dir.as_deref()));
        let _ = run_build(&root, &name, &[], watch.as_deref())?;
        let mut m = finish_mutation(
            var.clone(),
            "env",
            if value.is_some() { "set" } else { "unset" },
            &run,
            &base_digest,
            &digest,
            &base_rules,
            &bytes,
        );
        m.suggestion = Some(format!("cargo::rerun-if-env-changed={var}"));
        mutations.push(m);
    }

    let output_changing = mutations
        .iter()
        .filter(|m| m.verdict == "reruns_and_changes_output")
        .count() as u64;
    let output_neutral = mutations
        .iter()
        .filter(|m| m.verdict == "reruns_with_identical_output")
        .count() as u64;
    let ignored = mutations
        .iter()
        .filter(|m| m.verdict == "no_rerun")
        .count() as u64;
    let errors = mutations.iter().filter(|m| m.verdict == "error").count() as u64;

    let mut report = VerifyReport {
        schema: VERIFY_SCHEMA.to_string(),
        tool: crate::report::tool_info(),
        package: name,
        package_dir: opts.package_dir.to_string_lossy().into_owned(),
        baseline,
        summary: VerifySummary {
            mutations: mutations.len() as u64,
            output_changing,
            output_neutral,
            ignored,
            errors,
        },
        mutations,
        digest: String::new(),
    };
    report.digest = digest_of(&report);

    if !opts.keep && opts.scratch_root.is_none() {
        let _ = std::fs::remove_dir_all(&root);
    }
    Ok(report)
}

#[allow(clippy::too_many_arguments)]
fn finish_mutation(
    subject: String,
    scope: &str,
    mutation: &str,
    run: &BuildRun,
    base_digest: &str,
    digest: &str,
    base_rules: &BTreeSet<String>,
    bytes: &[u8],
) -> MutationResult {
    let changed = digest != base_digest;
    let rules = rule_set(bytes);
    let added: Vec<String> = rules.difference(base_rules).cloned().collect();
    let removed: Vec<String> = base_rules.difference(&rules).cloned().collect();

    let verdict = if !run.success {
        "error"
    } else if run.reran && changed {
        "reruns_and_changes_output"
    } else if run.reran {
        "reruns_with_identical_output"
    } else {
        "no_rerun"
    };

    let suggestion = match (verdict, scope) {
        ("reruns_and_changes_output", "env") => {
            Some(format!("cargo::rerun-if-env-changed={subject}"))
        }
        ("reruns_and_changes_output", _) => Some(format!("cargo::rerun-if-changed={subject}")),
        (_, "env") => None,
        _ => None,
    };

    MutationResult {
        subject,
        scope: scope.to_string(),
        mutation: mutation.to_string(),
        reran: run.reran,
        output_changed: changed,
        output_digest: digest.to_string(),
        rules_added: added,
        rules_removed: removed,
        verdict: verdict.to_string(),
        suggestion,
        error: if run.success {
            None
        } else {
            Some(tail(&run.stderr, 20))
        },
    }
}

fn pick_mutation(requested: &str, exists: bool, scope: &str) -> String {
    match requested {
        "auto" => {
            if scope == "directory" {
                "content".to_string()
            } else if exists {
                "content".to_string()
            } else {
                "create".to_string()
            }
        }
        other => other.to_string(),
    }
}

/// Apply a mutation, returning a description and an undo closure.
fn apply_file_mutation(
    path: &Path,
    mutation: &str,
    scope: &str,
) -> (Result<String, io::Error>, Box<dyn FnOnce()>) {
    let target = if scope == "directory" {
        match first_child(path) {
            Some(child) => child,
            None => path.join("obverse-probe-child"),
        }
    } else {
        path.to_path_buf()
    };

    let original = std::fs::read(&target).ok();

    let result = (|| -> io::Result<String> {
        match mutation {
            "delete" => {
                if target.is_dir() {
                    std::fs::remove_dir_all(&target)?;
                } else {
                    std::fs::remove_file(&target)?;
                }
                Ok(format!("deleted {}", target.display()))
            }
            "touch" => {
                if let Some(bytes) = &original {
                    // Rewrite identical bytes: the content hash is unchanged
                    // but the mtime moves, so Cargo's mtime rule fires.
                    std::fs::write(&target, bytes)?;
                } else {
                    std::fs::write(&target, b"obverse\n")?;
                }
                bump_mtime(&target)?;
                Ok(format!("touched mtime of {}", target.display()))
            }
            "create" => {
                if original.is_some() {
                    std::fs::write(&target, concat_original(original.as_deref()))?;
                } else {
                    std::fs::write(&target, b"obverse-created\n")?;
                }
                Ok(format!("created {}", target.display()))
            }
            // "content": change bytes but keep it parseable text where we can.
            _ => {
                if let Some(bytes) = &original {
                    std::fs::write(&target, concat_original(Some(bytes)))?;
                } else {
                    std::fs::write(&target, b"obverse-mutated\n")?;
                }
                Ok(format!("changed contents of {}", target.display()))
            }
        }
    })();

    let undo_target = target.clone();
    let undo = Box::new(move || match original {
        Some(bytes) => {
            let _ = std::fs::write(&undo_target, bytes);
        }
        None => {
            let _ = std::fs::remove_file(&undo_target);
        }
    });
    (result, undo)
}

fn concat_original(original: Option<&[u8]>) -> Vec<u8> {
    let mut v = original.unwrap_or_default().to_vec();
    v.extend_from_slice(b"\n# obverse mutation\n");
    v
}

fn bump_mtime(path: &Path) -> io::Result<()> {
    use std::fs::OpenOptions;
    use std::time::{Duration, SystemTime};
    let f = OpenOptions::new().write(true).open(path)?;
    let future = SystemTime::now() + Duration::from_secs(1);
    f.set_modified(future)?;
    Ok(())
}

fn first_child(dir: &Path) -> Option<PathBuf> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    entries.sort();
    entries.into_iter().next()
}

fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(lines);
    all[start..].join("\n")
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

pub fn digest_of(report: &VerifyReport) -> String {
    let mut clone = report.clone();
    clone.digest.clear();
    crate::util::sha256_hex(&serde_json::to_vec(&clone).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_id_matching() {
        assert!(matches_package("path+file:///w/p#demo@0.1.0", "demo"));
        assert!(matches_package(
            "registry+https://x#serde@1.0.0",
            "serde"
        ));
        assert!(!matches_package("path+file:///w/p#other@0.1.0", "demo"));
    }

    #[test]
    fn auto_mutation_creates_when_missing() {
        assert_eq!(pick_mutation("auto", false, "file"), "create");
        assert_eq!(pick_mutation("auto", true, "file"), "content");
        assert_eq!(pick_mutation("touch", true, "file"), "touch");
    }
}
