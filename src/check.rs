//! Reconciliation of observed inputs against the declared cache contract.
//!
//! The question this answers is narrow and answerable: *for the files and
//! environment variables this build script actually consulted, does
//! `rerun-if-changed` / `rerun-if-env-changed` cover them?* and its converse,
//! *does every declared rule correspond to something the script reads?*
//!
//! Deliberate choices:
//!   * system libraries (`/usr`, `/lib`, the sysroot, `/proc`) are suppressed
//!     and counted, never reported as missing rules. Watching `/usr/include`
//!     would make the build script rerun on every package upgrade and is not
//!     advice anyone should follow.
//!   * files the script generated itself (`OUT_DIR`, `target/.../build`) are
//!     suppressed for the same reason: they are outputs, not inputs.
//!   * a direction is never inferred from a *lack* of evidence. When the
//!     environment layer is unavailable, env rules are `unknown`, not `excess`.

use crate::directives::{ParsedOutput, Rule};
use crate::model::{Kind, PackageObservation, Presence};
use crate::util::{is_system_path, is_within, normalize};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const CHECK_SCHEMA: &str = "obverse.check/1";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Finding {
    pub kind: String,
    pub subject: String,
    pub detail: String,
    pub severity: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RuleStatus {
    pub kind: String,
    pub declared: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved: Option<String>,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PackageCheck {
    pub package: String,
    pub manifest_dir: Option<String>,
    pub observed_inputs: u64,
    pub covered: u64,
    pub suppressed_system: u64,
    pub suppressed_external: u64,
    pub suppressed_self_generated: u64,
    pub rules: Vec<RuleStatus>,
    pub findings: Vec<Finding>,
    pub verdict: String,
}

impl PackageCheck {
    pub fn error_count(&self) -> usize {
        self.findings
            .iter()
            .filter(|f| f.severity == "error")
            .count()
    }
    pub fn warning_count(&self) -> usize {
        self.findings
            .iter()
            .filter(|f| f.severity == "warning")
            .count()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OutputSource {
    pub label: String,
    pub digest: String,
    pub bytes: u64,
    pub rules: u64,
    pub malformed: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Summary {
    pub packages: u64,
    pub missing: u64,
    pub excess: u64,
    pub broken: u64,
    pub unknown: u64,
    pub suppressed_system: u64,
    pub suppressed_external: u64,
    pub suppressed_self_generated: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CheckReport {
    pub schema: String,
    pub tool: crate::report::ToolInfo,
    pub source_report_digest: String,
    pub source_outputs: Vec<OutputSource>,
    pub coverage: Coverage,
    pub build_failed: bool,
    pub packages: Vec<PackageCheck>,
    pub summary: Summary,
    pub verdict: String,
    pub digest: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Coverage {
    pub file_events: String,
    pub env: String,
    pub invalidations: Vec<String>,
    pub complete: bool,
}

#[derive(Clone, Debug, Default)]
pub struct CheckOptions {
    pub package: Option<String>,
    pub strict: bool,
    pub build_failed: bool,
    /// Treat a "possible" finding (probe of a path that did not exist) as an
    /// error rather than a warning.
    pub strict_probes: bool,
}

/// `.../target/<profile>/build/<pkg>-<hash>/out` -> `.../target`
fn target_dir_of(out_dir: &Path) -> Option<PathBuf> {
    let s = out_dir.to_string_lossy();
    if !s.contains("/build/") {
        return None;
    }
    out_dir.ancestors().nth(4).map(|p| p.to_path_buf())
}

/// Paths that belong to the toolchain rather than the project.
fn is_external(path: &str) -> bool {
    const NEEDLES: &[&str] = &[
        "/.cargo/registry/",
        "/.cargo/git/",
        "/.rustup/toolchains/",
        "/lib/rustlib/",
        "/lib/rust/",
    ];
    NEEDLES.iter().any(|n| path.contains(n))
}

/// Is `path` something this build script produced?
fn is_self_generated(path: &str, pkg: &PackageObservation, manifest: Option<&Path>) -> bool {
    if let Some(out) = &pkg.out_dir {
        let out = Path::new(out);
        if is_within(out, Path::new(path)) {
            return true;
        }
        // Everything below the target directory is build machinery (including
        // the loader's glibc-hwcaps probes next to the build-script binary).
        if let Some(target) = target_dir_of(out) {
            if is_within(&target, Path::new(path)) {
                return true;
            }
        }
    }
    if let Some(manifest) = manifest {
        let target = manifest.join("target");
        if is_within(&target, Path::new(path)) {
            return true;
        }
    }
    path.contains("/target/") && path.contains("/build/") && path.contains("/out/")
}

/// Obverse's own shim is an artefact of observation, not of the build.
fn is_instrumentation(path: &str) -> bool {
    path.contains("/obverse/shim/") || path.contains("/obverse/run-")
}

struct ResolvedRule {
    kind: &'static str,
    declared: String,
    resolved: Option<PathBuf>,
    is_dir: bool,
    exists: bool,
    legacy: bool,
    value: String,
}

fn resolve_rules(outputs: &[ParsedOutput], manifest: Option<&Path>) -> Vec<ResolvedRule> {
    let mut out = Vec::new();
    for parsed in outputs {
        for rule in &parsed.rules {
            match rule {
                Rule::Path { value, legacy } => {
                    let resolved = if Path::new(value).is_absolute() {
                        Some(normalize(Path::new("/"), Path::new(value)))
                    } else {
                        manifest.map(|m| normalize(m, Path::new(value)))
                    };
                    let (exists, is_dir) = match &resolved {
                        Some(p) => match std::fs::metadata(p) {
                            Ok(m) => (true, m.is_dir()),
                            Err(_) => (false, false),
                        },
                        None => (false, false),
                    };
                    out.push(ResolvedRule {
                        kind: "path",
                        declared: value.clone(),
                        resolved,
                        is_dir,
                        exists,
                        legacy: *legacy,
                        value: value.clone(),
                    });
                }
                Rule::Env { value, legacy } => out.push(ResolvedRule {
                    kind: "env",
                    declared: value.clone(),
                    resolved: None,
                    is_dir: false,
                    exists: false,
                    legacy: *legacy,
                    value: value.clone(),
                }),
            }
        }
    }
    out
}

pub fn check_package(
    pkg: &PackageObservation,
    outputs: &[ParsedOutput],
    opts: &CheckOptions,
) -> PackageCheck {
    let manifest = pkg.manifest_dir.as_ref().map(PathBuf::from);
    let rules = resolve_rules(outputs, manifest.as_deref());

    let mut covered = 0u64;
    let mut suppressed_system = 0u64;
    let mut suppressed_external = 0u64;
    let mut suppressed_self = 0u64;
    let mut findings: Vec<Finding> = Vec::new();
    let mut covered_rule: Vec<bool> = vec![false; rules.len()];
    // A directory that was enumerated already covers its own `open` record,
    // which is a probe: report one dependency per path, not one per syscall
    // flavour.
    let enumerated: std::collections::BTreeSet<&str> = pkg
        .inputs
        .iter()
        .filter(|i| i.kind == Kind::Enumerate)
        .map(|i| i.path.as_str())
        .collect();

    // --- observed inputs -> rules -----------------------------------------
    for input in &pkg.inputs {
        let path = input.path.as_str();
        if input.kind != Kind::Enumerate && enumerated.contains(path) {
            continue;
        }

        if is_self_generated(path, pkg, manifest.as_deref()) {
            suppressed_self += 1;
            continue;
        }

        let mut hit = None;
        for (i, rule) in rules.iter().enumerate() {
            if rule.kind != "path" {
                continue;
            }
            if let Some(resolved) = &rule.resolved {
                let rp = resolved.to_string_lossy();
                if rp == path || is_within(resolved, Path::new(path)) {
                    hit = Some(i);
                    break;
                }
            }
        }

        if let Some(i) = hit {
            covered_rule[i] = true;
            covered += 1;
            continue;
        }

        // `build.rs` and `Cargo.toml` are watched by Cargo itself.
        if let Some(m) = &manifest {
            let build_rs = m.join("build.rs");
            let cargo_toml = m.join("Cargo.toml");
            let p = Path::new(path);
            if p == build_rs || p == cargo_toml || path == build_rs.to_string_lossy() {
                covered += 1;
                continue;
            }
        }

        if is_instrumentation(path) || is_system_path(path) {
            suppressed_system += 1;
            continue;
        }
        if is_external(path) {
            suppressed_external += 1;
            continue;
        }

        let severity = match input.kind {
            Kind::Read | Kind::Enumerate | Kind::Readlink => "error",
            Kind::Probe => {
                if input.presence == Presence::Absent {
                    "warning"
                } else if opts.strict_probes {
                    "error"
                } else {
                    "warning"
                }
            }
            _ => "info",
        };

        let detail = match (input.kind, input.presence) {
            (Kind::Enumerate, _) => "directory was enumerated; its entries are an input".to_string(),
            (Kind::Readlink, _) => "symlink target was read".to_string(),
            (Kind::Probe, Presence::Absent) => {
                "existence was probed and the path was missing; if it appears later the output may change".to_string()
            }
            (Kind::Probe, Presence::Mixed) => {
                "existence probe produced both present and absent results".to_string()
            }
            (Kind::Read, Presence::Absent) => {
                "read was attempted but the path was missing".to_string()
            }
            (Kind::Read, _) => "file content was read".to_string(),
            _ => "path was touched".to_string(),
        };

        findings.push(Finding {
            kind: "missing".to_string(),
            subject: path.to_string(),
            detail,
            severity: severity.to_string(),
            suggestion: Some(suggest_rule(path, manifest.as_deref())),
        });
    }

    // --- rules -> observations ---------------------------------------------
    let env_observable = pkg.env_observable;
    let mut rule_status = Vec::with_capacity(rules.len());
    for (i, rule) in rules.iter().enumerate() {
        if rule.kind == "path" {
            let status = if !rule.exists {
                findings.push(Finding {
                    kind: "broken".to_string(),
                    subject: rule.declared.clone(),
                    detail: match &rule.resolved {
                        Some(p) => format!(
                            "declared path does not exist at check time ({}); Cargo cannot watch it",
                            p.display()
                        ),
                        None => "declared path is relative but the package manifest directory is unknown".to_string(),
                    },
                    severity: "warning".to_string(),
                    suggestion: None,
                });
                "broken"
            } else if covered_rule[i] {
                "covered"
            } else {
                findings.push(Finding {
                    kind: "excess".to_string(),
                    subject: rule.declared.clone(),
                    detail: if rule.is_dir {
                        "a directory rule was declared but no file underneath it was observed as an input".to_string()
                    } else {
                        "declared rule was never observed as an input during this build".to_string()
                    },
                    severity: if opts.strict { "error" } else { "info" }.to_string(),
                    suggestion: None,
                });
                "excess"
            };
            rule_status.push(RuleStatus {
                kind: "path".to_string(),
                declared: rule.declared.clone(),
                resolved: rule
                    .resolved
                    .as_ref()
                    .map(|p| p.to_string_lossy().into_owned()),
                status: status.to_string(),
                detail: if rule.legacy {
                    Some("uses the legacy `cargo:` single-colon spelling".to_string())
                } else {
                    None
                },
            });
            continue;
        }

        // Environment rules.
        let declared = &rule.value;
        let observed = pkg.env.iter().find(|e| &e.name == declared);
        let status = match (observed, env_observable) {
            (Some(_), _) => "covered",
            (None, Some(true)) => {
                findings.push(Finding {
                    kind: "excess".to_string(),
                    subject: declared.clone(),
                    detail: "declared env rule was never queried by the build script".to_string(),
                    severity: if opts.strict { "error" } else { "info" }.to_string(),
                    suggestion: None,
                });
                "excess"
            }
            (None, _) => {
                findings.push(Finding {
                    kind: "unknown".to_string(),
                    subject: declared.clone(),
                    detail: if env_observable == Some(false) {
                        "the environment layer was not active for this build script (static link, non-glibc or LD_PRELOAD stripped), so this rule was neither confirmed nor refuted".to_string()
                    } else {
                        "no build script ran for this package, so this rule was not exercised".to_string()
                    },
                    severity: "info".to_string(),
                    suggestion: None,
                });
                "unknown"
            }
        };
        rule_status.push(RuleStatus {
            kind: "env".to_string(),
            declared: declared.clone(),
            resolved: None,
            status: status.to_string(),
            detail: if rule.legacy {
                Some("uses the legacy `cargo:` single-colon spelling".to_string())
            } else {
                None
            },
        });
    }

    // --- observed env without a rule ---------------------------------------
    for env in &pkg.env {
        if rules.iter().any(|r| r.kind == "env" && r.value == env.name) {
            continue;
        }
        // Cargo sets and tracks a number of variables itself.
        if is_cargo_tracked_env(&env.name) {
            continue;
        }
        findings.push(Finding {
            kind: "missing".to_string(),
            subject: env.name.clone(),
            detail: if env.presence == Presence::Absent {
                "the build script queried this variable and it was unset; setting it may change the output".to_string()
            } else {
                "the build script read this variable; changing it may change the output".to_string()
            },
            severity: "error".to_string(),
            suggestion: Some(format!("cargo::rerun-if-env-changed={}", env.name)),
        });
    }

    // Malformed directives are contract breakage regardless of observations.
    for parsed in outputs {
        for m in &parsed.malformed {
            findings.push(Finding {
                kind: "broken".to_string(),
                subject: format!("line {}", m.line),
                detail: format!("{} ({})", m.detail, m.excerpt),
                severity: "error".to_string(),
                suggestion: None,
            });
        }
    }

    // Collapse duplicate findings for the same subject (a path can be both
    // opened and stat'ed; the developer needs one line, not two).
    let mut merged: Vec<Finding> = Vec::new();
    for f in findings {
        if let Some(existing) = merged
            .iter_mut()
            .find(|e| e.kind == f.kind && e.subject == f.subject)
        {
            if !existing.detail.contains(&f.detail) {
                existing.detail.push_str("; ");
                existing.detail.push_str(&f.detail);
            }
            if severity_rank(&f.severity) < severity_rank(&existing.severity) {
                existing.severity = f.severity;
            }
            continue;
        }
        merged.push(f);
    }
    let mut findings = merged;
    findings.sort_by(|a, b| {
        severity_rank(&a.severity)
            .cmp(&severity_rank(&b.severity))
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.subject.cmp(&b.subject))
    });
    rule_status.sort_by(|a, b| a.declared.cmp(&b.declared).then(a.kind.cmp(&b.kind)));

    let errors = findings.iter().filter(|f| f.severity == "error").count();
    let verdict = if errors > 0 {
        "needs_attention"
    } else if findings.is_empty() {
        "clean"
    } else {
        "warnings"
    };

    PackageCheck {
        package: pkg.name.clone(),
        manifest_dir: pkg.manifest_dir.clone(),
        observed_inputs: pkg.inputs.len() as u64,
        covered,
        suppressed_system,
        suppressed_external,
        suppressed_self_generated: suppressed_self,
        rules: rule_status,
        findings,
        verdict: verdict.to_string(),
    }
}

fn severity_rank(s: &str) -> u8 {
    match s {
        "error" => 0,
        "warning" => 1,
        _ => 2,
    }
}

/// Environment variables whose values Cargo already feeds into the rebuild
/// decision; asking for a rule on them is noise.
fn is_cargo_tracked_env(name: &str) -> bool {
    name.starts_with("CARGO_") || name == "OUT_DIR" || name == "TARGET"
}

fn suggest_rule(path: &str, manifest: Option<&Path>) -> String {
    if let Some(m) = manifest {
        if let Ok(rel) = Path::new(path).strip_prefix(m) {
            return format!("cargo::rerun-if-changed={}", rel.display());
        }
    }
    format!("cargo::rerun-if-changed={path}")
}

pub fn check(
    source_report_digest: &str,
    source_outputs: Vec<OutputSource>,
    packages: &[PackageObservation],
    outputs_by_package: &[(String, Vec<ParsedOutput>)],
    coverage: Coverage,
    opts: &CheckOptions,
) -> CheckReport {
    let mut checked = Vec::new();
    for pkg in packages {
        if let Some(filter) = &opts.package {
            if &pkg.name != filter {
                continue;
            }
        }
        let outs = outputs_by_package
            .iter()
            .find(|(name, _)| name == &pkg.name)
            .map(|(_, v)| v.as_slice())
            .unwrap_or(&[]);
        checked.push(check_package(pkg, outs, opts));
    }

    let mut summary = Summary {
        packages: checked.len() as u64,
        missing: 0,
        excess: 0,
        broken: 0,
        unknown: 0,
        suppressed_system: 0,
        suppressed_external: 0,
        suppressed_self_generated: 0,
    };
    for c in &checked {
        for f in &c.findings {
            match f.kind.as_str() {
                "missing" => summary.missing += 1,
                "excess" => summary.excess += 1,
                "broken" => summary.broken += 1,
                "unknown" => summary.unknown += 1,
                _ => {}
            }
        }
        summary.suppressed_system += c.suppressed_system;
        summary.suppressed_external += c.suppressed_external;
        summary.suppressed_self_generated += c.suppressed_self_generated;
    }

    let errors: usize = checked.iter().map(|c| c.error_count()).sum();
    let verdict = if !coverage.complete {
        "inconclusive"
    } else if errors > 0 {
        "needs_attention"
    } else if summary.unknown > 0 {
        "inconclusive"
    } else if checked.is_empty() {
        "empty"
    } else {
        "clean"
    };

    let mut report = CheckReport {
        schema: CHECK_SCHEMA.to_string(),
        tool: crate::report::tool_info(),
        source_report_digest: source_report_digest.to_string(),
        source_outputs,
        coverage,
        build_failed: opts.build_failed,
        packages: checked,
        summary,
        verdict: verdict.to_string(),
        digest: String::new(),
    };
    report.digest = check_digest(&report);
    report
}

pub fn check_digest(report: &CheckReport) -> String {
    let mut clone = report.clone();
    clone.digest.clear();
    crate::util::sha256_hex(&serde_json::to_vec(&clone).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{EnvObservation, PathObservation};

    fn pkg(inputs: Vec<PathObservation>) -> PackageObservation {
        let mut p = PackageObservation::new("demo".to_string());
        p.manifest_dir = Some("/work/demo".to_string());
        p.env_observable = Some(true);
        p.inputs = inputs;
        p
    }

    fn read(path: &str) -> PathObservation {
        PathObservation {
            path: path.to_string(),
            kind: Kind::Read,
            presence: Presence::Present,
            hits: 1,
        }
    }

    fn parse(s: &str) -> ParsedOutput {
        crate::directives::parse(s.as_bytes())
    }

    #[test]
    fn covered_and_missing_are_separated() {
        let p = pkg(vec![
            read("/work/demo/data/a.txt"),
            read("/work/demo/data/other.txt"),
        ]);
        let out = parse("cargo::rerun-if-changed=data/a.txt\n");
        let c = check_package(&p, &[out], &CheckOptions::default());
        assert_eq!(c.covered, 1);
        let missing: Vec<_> = c.findings.iter().filter(|f| f.kind == "missing").collect();
        assert_eq!(missing.len(), 1);
        assert!(missing[0].subject.ends_with("other.txt"));
        assert_eq!(c.verdict, "needs_attention");
    }

    #[test]
    fn directory_rule_covers_children() {
        let root = std::env::temp_dir().join(format!(
            "obverse-check-dir-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("assets/x")).unwrap();
        std::fs::write(root.join("assets/x/y.png"), b"png").unwrap();
        let mut p = pkg(vec![read(&format!("{}/assets/x/y.png", root.display()))]);
        p.manifest_dir = Some(root.to_string_lossy().into_owned());
        let out = parse("cargo::rerun-if-changed=assets\n");
        let c = check_package(&p, &[out], &CheckOptions::default());
        assert_eq!(c.covered, 1);
        assert!(c.findings.is_empty(), "{:?}", c.findings);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn system_paths_are_suppressed_not_flagged() {
        let p = pkg(vec![read("/usr/include/stdio.h")]);
        let out = parse("");
        let c = check_package(&p, &[out], &CheckOptions::default());
        assert_eq!(c.suppressed_system, 1);
        assert!(c.findings.is_empty());
        assert_eq!(c.verdict, "clean");
    }

    #[test]
    fn env_rule_without_shim_is_unknown_not_excess() {
        let mut p = pkg(vec![]);
        p.env_observable = Some(false);
        let out = parse("cargo::rerun-if-env-changed=CC\n");
        let c = check_package(&p, &[out], &CheckOptions::default());
        assert!(c.findings.iter().any(|f| f.kind == "unknown"));
        assert!(!c.findings.iter().any(|f| f.kind == "excess"));
    }

    #[test]
    fn observed_env_without_rule_is_missing() {
        let mut p = pkg(vec![]);
        p.env = vec![EnvObservation {
            name: "TARGET_ARCH".to_string(),
            presence: Presence::Present,
            secure: false,
            hits: 1,
        }];
        let c = check_package(&p, &[parse("")], &CheckOptions::default());
        assert!(c
            .findings
            .iter()
            .any(|f| f.kind == "missing" && f.subject == "TARGET_ARCH"));
    }

    #[test]
    fn cargo_tracked_env_is_ignored() {
        let mut p = pkg(vec![]);
        p.env = vec![EnvObservation {
            name: "CARGO_CFG_TARGET_OS".to_string(),
            presence: Presence::Present,
            secure: false,
            hits: 1,
        }];
        let c = check_package(&p, &[parse("")], &CheckOptions::default());
        assert!(c.findings.is_empty());
    }

    #[test]
    fn missing_declared_path_is_broken() {
        let p = pkg(vec![]);
        let c = check_package(
            &p,
            &[parse("cargo::rerun-if-changed=/nonexistent/xyz\n")],
            &CheckOptions::default(),
        );
        assert!(c.findings.iter().any(|f| f.kind == "broken"));
    }

    #[test]
    fn self_generated_files_are_suppressed() {
        let mut p = pkg(vec![read(
            "/work/demo/target/debug/build/demo-1/out/gen.rs",
        )]);
        p.out_dir = Some("/work/demo/target/debug/build/demo-1/out".to_string());
        let c = check_package(&p, &[parse("")], &CheckOptions::default());
        assert_eq!(c.suppressed_self_generated, 1);
        assert!(c.findings.is_empty());
    }
}
