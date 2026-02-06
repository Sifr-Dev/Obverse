//! CLI entry point.

use clap::{Args, Parser, Subcommand};
use obverse::check::{self, CheckOptions};
use obverse::directives::{self, ParsedOutput};
use obverse::model::PackageObservation;
use obverse::pipeline::{self, PipelineOptions};
use obverse::report::{self, TraceReport};
use obverse::trace::TraceMode;
use obverse::{util, verify};
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Exit codes are part of the interface and documented in README.md.
const EXIT_OK: u8 = 0;
const EXIT_FINDINGS: u8 = 1;
const EXIT_USAGE: u8 = 2;
const EXIT_INCONCLUSIVE: u8 = 3;

#[derive(Parser, Debug)]
#[command(
    name = "obverse",
    version,
    about = "Verify Cargo build-script cache contracts on Linux",
    long_about = "Obverse observes a real `cargo build` under a Linux x86_64 ptrace \
supervisor, then reconciles the files and environment variables each build script \
actually consulted with the `cargo::rerun-if-changed` / `cargo::rerun-if-env-changed` \
rules it declared.\n\n\
It is not a cache, a sandbox, an SBOM generator or a syscall browser. It does not \
claim hermeticity or security isolation."
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Run a command under observation and write a canonical report.
    Trace(TraceArgs),
    /// Reconcile observed inputs with a saved build-script output file.
    Check(CheckArgs),
    /// Mutate an input in an isolated copy and see whether the script reruns.
    Verify(VerifyArgs),
    /// Environment shim utilities.
    Shim(ShimArgs),
    /// Diagnose whether this host can trace at all.
    Doctor,
}

#[derive(Args, Debug)]
struct TraceArgs {
    /// Where to write the canonical JSON report.
    #[arg(short, long, default_value = "obverse.json")]
    out: PathBuf,

    /// Tracing backend: auto (seccomp, falling back to full syscall tracing),
    /// seccomp, or syscall.
    #[arg(long, default_value = "auto")]
    mode: String,

    /// Do not load the LD_PRELOAD environment shim; env coverage becomes
    /// unavailable instead of guessed.
    #[arg(long)]
    no_shim: bool,

    /// Bounded event queue capacity. Overflow marks the report incomplete
    /// instead of growing memory without limit.
    #[arg(long, default_value_t = 65536)]
    queue_capacity: usize,

    /// Block instead of dropping events when the queue is full.
    #[arg(long)]
    strict_queue: bool,

    /// Cap on distinct observed paths per package.
    #[arg(long, default_value_t = 200_000)]
    max_paths: usize,

    /// Print the report summary to stderr after writing it.
    #[arg(long)]
    quiet: bool,

    /// The command to run, e.g. `-- cargo build --locked`.
    #[arg(trailing_var_arg = true, required = true)]
    command: Vec<OsString>,
}

#[derive(Args, Debug)]
struct CheckArgs {
    /// The report produced by `obverse trace`.
    #[arg(long)]
    report: PathBuf,

    /// A saved build-script output file. Use `NAME=PATH` to attribute it to a
    /// package explicitly, or repeat the flag.
    #[arg(long = "output")]
    outputs: Vec<String>,

    /// Auto-discover `build/<pkg>-<hash>/output` files under a target dir.
    #[arg(long)]
    from_target_dir: Option<PathBuf>,

    /// Only analyse this package.
    #[arg(long)]
    package: Option<String>,

    /// Treat "declared but never observed" rules as errors.
    #[arg(long)]
    strict: bool,

    /// The build script failed: findings are still reported, but the run is
    /// described as an error-path analysis.
    #[arg(long)]
    build_failed: bool,

    /// Where to write the JSON check report (defaults to stdout only).
    #[arg(long)]
    json_out: Option<PathBuf>,

    /// Print the full JSON report to stdout as well as the summary.
    #[arg(long)]
    print_json: bool,
}

#[derive(Args, Debug)]
struct VerifyArgs {
    /// Package directory to copy into a scratch tree.
    #[arg(long)]
    package: PathBuf,

    /// Input file or directory to mutate. Repeatable.
    #[arg(long = "input", required = true)]
    inputs: Vec<PathBuf>,

    /// Environment mutation, `NAME=VALUE` or `unset:NAME`. Repeatable.
    #[arg(long = "env")]
    env: Vec<String>,

    /// Mutation kind: auto, content, touch, delete.
    #[arg(long, default_value = "auto")]
    mutation: String,

    /// Keep the scratch directory.
    #[arg(long)]
    keep: bool,

    /// Where to write the JSON report.
    #[arg(long)]
    json_out: Option<PathBuf>,
}

#[derive(Args, Debug)]
struct ShimArgs {
    #[command(subcommand)]
    command: ShimCommands,
}

#[derive(Subcommand, Debug)]
enum ShimCommands {
    /// Print the path of the materialised LD_PRELOAD shim.
    Path,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let code = match cli.command {
        Commands::Trace(a) => cmd_trace(a),
        Commands::Check(a) => cmd_check(a),
        Commands::Verify(a) => cmd_verify(a),
        Commands::Shim(a) => cmd_shim(a),
        Commands::Doctor => cmd_doctor(),
    };
    ExitCode::from(code)
}

fn parse_mode(s: &str) -> Result<TraceMode, u8> {
    match s {
        "auto" => Ok(TraceMode::Auto),
        "seccomp" => Ok(TraceMode::Seccomp),
        "syscall" => Ok(TraceMode::Syscall),
        other => {
            eprintln!("obverse: unknown --mode `{other}` (expected auto, seccomp or syscall)");
            Err(EXIT_USAGE)
        }
    }
}

fn cmd_trace(args: TraceArgs) -> u8 {
    let mode = match parse_mode(&args.mode) {
        Ok(m) => m,
        Err(c) => return c,
    };
    let opts = PipelineOptions {
        command: args.command.clone(),
        requested_mode: mode,
        use_shim: !args.no_shim,
        queue_capacity: args.queue_capacity,
        strict_queue: args.strict_queue,
        max_paths_per_package: args.max_paths,
        scratch_root: None,
    };

    match pipeline::run(opts) {
        Ok(result) => {
            let json = report::to_canonical_json(&result.report);
            if let Err(e) = util::write_atomic(&args.out, json.as_bytes()) {
                eprintln!("obverse: could not write {}: {e}", args.out.display());
                return EXIT_USAGE;
            }
            if !args.quiet {
                print_trace_summary(&result.report, &args.out);
            }
            result.exit_code.clamp(0, 255) as u8
        }
        Err(e) => {
            eprintln!("obverse: trace failed: {e}");
            EXIT_USAGE
        }
    }
}

fn print_trace_summary(report: &TraceReport, out: &Path) {
    let t = &report.trace;
    eprintln!(
        "obverse: traced `{}` (mode {}, env {}, {} events, {} processes, {} packages)",
        t.command.join(" "),
        t.mode,
        t.env_coverage,
        t.counters.events,
        t.counters.processes,
        t.counters.packages
    );
    for pkg in &report.packages {
        let inputs = pkg.inputs.len();
        let probes = pkg
            .inputs
            .iter()
            .filter(|i| i.kind == obverse::model::Kind::Probe)
            .count();
        let envs = pkg.env.len();
        let children = pkg
            .children
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>()
            .join(",");
        eprintln!(
            "  {:<28} {inputs:>5} inputs ({probes} probes), {envs:>3} env names, children: [{}]",
            pkg.name,
            if children.is_empty() { "-" } else { &children }
        );
    }
    if !t.complete {
        eprintln!(
            "  ! report is INCOMPLETE ({}) — verdicts that depend on missing events are unknown",
            t.invalidations.join(", ")
        );
    }
    if t.counters.dropped > 0 {
        eprintln!(
            "  ! {} events were dropped by the bounded queue",
            t.counters.dropped
        );
    }
    eprintln!("  report: {}", out.display());
    eprintln!("  digest: {}", report.digest);
}

fn read_output_spec(spec: &str) -> Result<(Option<String>, PathBuf), String> {
    match spec.split_once('=') {
        Some((name, path)) if !name.is_empty() && !path.is_empty() && !path.contains('/') => {
            Ok((Some(name.to_string()), PathBuf::from(path)))
        }
        _ => Ok((None, PathBuf::from(spec))),
    }
}

fn discover_outputs(target_dir: &Path) -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    // Accept either the target directory itself or a profile directory
    // (`target` or `target/debug`); both are natural arguments.
    let mut roots = vec![target_dir.join("build")];
    if let Ok(entries) = std::fs::read_dir(target_dir) {
        for entry in entries.flatten() {
            let candidate = entry.path().join("build");
            if candidate.is_dir() {
                roots.push(candidate);
            }
        }
    }
    for build_root in roots {
        scan_build_root(&build_root, &mut found);
    }
    found.sort();
    found.dedup();
    found
}

fn scan_build_root(build_root: &Path, found: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(build_root) else {
        return;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let package = package_from_dir_name(&entry.file_name().to_string_lossy());
        if let Some(output) = directives::locate_output(&dir) {
            found.push((package, output));
            continue;
        }
        // Current Cargo nests one more level: build/<pkg>/<hash>/run/stdout.
        if let Ok(sub) = std::fs::read_dir(&dir) {
            for child in sub.flatten() {
                if let Some(output) = directives::locate_output(&child.path()) {
                    found.push((package.clone(), output));
                }
            }
        }
    }
}

/// `demo-8039096c4aac811a` -> `demo`; `demo` -> `demo`.
fn package_from_dir_name(raw: &str) -> String {
    if let Some(idx) = raw.rfind('-') {
        let (name, hash) = raw.split_at(idx);
        let hash = &hash[1..];
        let looks_like_hash = (8..=16).contains(&hash.len())
            && hash.chars().all(|c| c.is_ascii_hexdigit())
            && !name.is_empty();
        if looks_like_hash {
            return name.to_string();
        }
    }
    raw.to_string()
}

fn cmd_check(args: CheckArgs) -> u8 {
    let report_bytes = match std::fs::read(&args.report) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("obverse: cannot read {}: {e}", args.report.display());
            return EXIT_USAGE;
        }
    };
    let trace_report: TraceReport = match serde_json::from_slice(&report_bytes) {
        Ok(r) => r,
        Err(e) => {
            eprintln!(
                "obverse: {} is not an obverse trace report: {e}",
                args.report.display()
            );
            return EXIT_USAGE;
        }
    };

    let mut explicit: Vec<(Option<String>, PathBuf)> = Vec::new();
    for spec in &args.outputs {
        match read_output_spec(spec) {
            Ok(v) => explicit.push(v),
            Err(e) => {
                eprintln!("obverse: {e}");
                return EXIT_USAGE;
            }
        }
    }
    if let Some(dir) = &args.from_target_dir {
        for (pkg, path) in discover_outputs(dir) {
            explicit.push((Some(pkg), path));
        }
    }
    if explicit.is_empty() {
        eprintln!(
            "obverse: nothing to check — pass --output PATH (the build script's \
saved `output` file) or --from-target-dir DIR"
        );
        return EXIT_USAGE;
    }

    let mut per_package: Vec<(String, Vec<ParsedOutput>)> = Vec::new();
    let mut sources = Vec::new();
    for (pkg, path) in explicit {
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("obverse: cannot read {}: {e}", path.display());
                return EXIT_USAGE;
            }
        };
        let parsed = directives::parse(&bytes);
        sources.push(check::OutputSource {
            label: path.to_string_lossy().into_owned(),
            digest: parsed.digest.clone(),
            bytes: parsed.bytes,
            rules: parsed.rules.len() as u64,
            malformed: parsed.malformed.len() as u64,
        });
        let names: Vec<String> = match pkg {
            Some(name) => vec![name],
            None => {
                let inferred = infer_package(&path);
                match inferred {
                    Some(name) => vec![name],
                    None => trace_report
                        .packages
                        .iter()
                        .map(|p| p.name.clone())
                        .collect(),
                }
            }
        };
        for name in names {
            match per_package.iter_mut().find(|(n, _)| n == &name) {
                Some((_, list)) => list.push(parsed.clone()),
                None => per_package.push((name, vec![parsed.clone()])),
            }
        }
    }

    let opts = CheckOptions {
        package: args.package.clone(),
        strict: args.strict,
        build_failed: args.build_failed,
        strict_probes: args.strict,
    };

    let coverage = check::Coverage {
        file_events: if trace_report.trace.complete {
            "full".to_string()
        } else {
            "incomplete".to_string()
        },
        env: trace_report.trace.env_coverage.clone(),
        invalidations: trace_report.trace.invalidations.clone(),
        complete: trace_report.trace.complete,
    };

    let result = check::check(
        &trace_report.digest,
        sources,
        &trace_report.packages,
        &per_package,
        coverage,
        &opts,
    );

    if let Some(path) = &args.json_out {
        let json = report::to_canonical_json(&result);
        if let Err(e) = util::write_atomic(path, json.as_bytes()) {
            eprintln!("obverse: could not write {}: {e}", path.display());
            return EXIT_USAGE;
        }
    }
    if args.print_json {
        print!("{}", report::to_canonical_json(&result));
    }
    print_check_summary(&result);

    match result.verdict.as_str() {
        "clean" => EXIT_OK,
        "needs_attention" => EXIT_FINDINGS,
        "inconclusive" => EXIT_INCONCLUSIVE,
        "empty" => EXIT_USAGE,
        _ => EXIT_OK,
    }
}

/// `target/debug/build/<pkg>-<hash>/output` -> `<pkg>`
fn infer_package(path: &Path) -> Option<String> {
    let dir = path.parent()?;
    // Either `build/<pkg>-<hash>/output` or `build/<pkg>/<hash>/output`.
    let parent = dir.parent()?;
    let candidate = if dir
        .file_name()
        .map(|n| n.to_string_lossy().chars().all(|c| c.is_ascii_hexdigit()))
        .unwrap_or(false)
    {
        parent
    } else {
        dir
    };
    Some(package_from_dir_name(
        &candidate.file_name()?.to_string_lossy(),
    ))
}

fn print_check_summary(result: &check::CheckReport) {
    let s = &result.summary;
    println!(
        "obverse check: {} package(s), {s_missing} missing, {s_excess} excess, {s_broken} broken, {s_unknown} unknown",
        s.packages,
        s_missing = s.missing,
        s_excess = s.excess,
        s_broken = s.broken,
        s_unknown = s.unknown,
    );
    println!(
        "  suppressed: {} system paths, {} toolchain/registry paths, {} self-generated paths (not reported as missing rules)",
        s.suppressed_system, s.suppressed_external, s.suppressed_self_generated
    );
    if result.coverage.env != "full" {
        println!(
            "  env coverage: {} (declared env rules are reported as unknown, not as excess)",
            result.coverage.env
        );
    }
    for pkg in &result.packages {
        println!(
            "\n  {} [{}]  {} inputs, {} covered, {} rules",
            pkg.package,
            pkg.verdict,
            pkg.observed_inputs,
            pkg.covered,
            pkg.rules.len()
        );
        for finding in &pkg.findings {
            println!(
                "    {:<6} {:<8} {} — {}",
                finding.severity, finding.kind, finding.subject, finding.detail
            );
            if let Some(sugg) = &finding.suggestion {
                println!("           suggestion: {sugg}");
            }
        }
    }
    println!(
        "\n  verdict: {} (digest {})",
        result.verdict,
        &result.digest[..16.min(result.digest.len())]
    );
}

fn cmd_verify(args: VerifyArgs) -> u8 {
    let env = match parse_env(&args.env) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("obverse: {e}");
            return EXIT_USAGE;
        }
    };
    let opts = verify::VerifyOptions {
        package_dir: args.package.clone(),
        inputs: args.inputs.clone(),
        env,
        mutation: args.mutation.clone(),
        keep: args.keep,
        scratch_root: None,
    };
    match verify::verify(&opts) {
        Ok(result) => {
            let json = report::to_canonical_json(&result);
            if let Some(path) = &args.json_out {
                if let Err(e) = util::write_atomic(path, json.as_bytes()) {
                    eprintln!("obverse: could not write {}: {e}", path.display());
                    return EXIT_USAGE;
                }
            }
            println!(
                "obverse verify: {} ({} mutations: {} change output, {} output-neutral, {} ignored, {} errors)",
                result.package,
                result.summary.mutations,
                result.summary.output_changing,
                result.summary.output_neutral,
                result.summary.ignored,
                result.summary.errors
            );
            if result.baseline.nondeterministic {
                println!(
                    "  ! warning: a warm rebuild ran the build script again; this package is not stable under its own contract"
                );
            }
            for m in &result.mutations {
                println!(
                    "  {:<10} {:<16} {} {}",
                    m.verdict,
                    m.mutation,
                    m.subject,
                    if m.output_changed {
                        "(output changed)"
                    } else {
                        ""
                    }
                );
                if let Some(s) = &m.suggestion {
                    println!("             suggestion: {s}");
                }
            }
            if result.summary.errors > 0 {
                EXIT_FINDINGS
            } else {
                EXIT_OK
            }
        }
        Err(e) => {
            eprintln!("obverse: verify failed: {e}");
            EXIT_USAGE
        }
    }
}

fn parse_env(specs: &[String]) -> Result<Vec<(String, Option<String>)>, String> {
    let mut out = Vec::new();
    for spec in specs {
        if let Some(name) = spec.strip_prefix("unset:") {
            if name.is_empty() {
                return Err("empty variable name after `unset:`".to_string());
            }
            out.push((name.to_string(), None));
        } else if let Some((k, v)) = spec.split_once('=') {
            if k.is_empty() {
                return Err(format!("invalid --env `{spec}`"));
            }
            out.push((k.to_string(), Some(v.to_string())));
        } else {
            return Err(format!(
                "invalid --env `{spec}`: use NAME=VALUE or unset:NAME"
            ));
        }
    }
    Ok(out)
}

fn cmd_shim(_args: ShimArgs) -> u8 {
    match pipeline::extract_shim() {
        Ok(path) => {
            println!("{}", path.display());
            std::io::stdout().flush().ok();
            EXIT_OK
        }
        Err(e) => {
            eprintln!("obverse: {e}");
            EXIT_USAGE
        }
    }
}

fn cmd_doctor() -> u8 {
    println!("obverse doctor");
    println!("  version: {}", env!("CARGO_PKG_VERSION"));
    let host = report::host_info();
    println!(
        "  host: {} {} ({}, kernel {})",
        host.os, host.arch, host.libc, host.kernel
    );
    let yama = std::fs::read_to_string("/proc/sys/kernel/yama/ptrace_scope")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "unavailable".to_string());
    println!("  yama ptrace_scope: {yama} (0 or 1 required for the supervisor)");
    let seccomp = std::fs::read_to_string("/proc/sys/kernel/seccomp/actions_avail")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "unavailable".to_string());
    println!("  seccomp actions: {seccomp}");
    match pipeline::extract_shim() {
        Ok(p) => println!("  env shim: {}", p.display()),
        Err(e) => println!("  env shim: unavailable ({e})"),
    }
    println!(
        "  cgroup memory limit: {}",
        std::fs::read_to_string("/sys/fs/cgroup/memory.max")
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "unavailable".to_string())
    );
    EXIT_OK
}

#[allow(dead_code)]
fn unused(_: &PackageObservation) {}
