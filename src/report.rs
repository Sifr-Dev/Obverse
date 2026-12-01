//! Canonical report construction and digests.
//!
//! The report is the contract between `trace`, `check` and `verify`, and the
//! artifact people paste into issues. It is therefore:
//!   * canonical: no timestamps, no pids, no addresses, stable key and array
//!     order, so the same build produces byte-identical JSON and the same
//!     digest;
//!   * value-free: paths, names, counts and verdicts only.

use crate::model::PackageObservation;
use crate::trace::{TraceMode, TraceStats};
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering;

pub const REPORT_SCHEMA: &str = "obverse.report/1";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolInfo {
    pub name: String,
    pub version: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HostInfo {
    pub os: String,
    pub arch: String,
    pub libc: String,
    pub kernel: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Counters {
    pub processes: u64,
    pub events: u64,
    pub dropped: u64,
    pub packages: u64,
    pub path_observations: u64,
    pub env_names: u64,
    pub unattributed_events: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TraceMeta {
    pub command: Vec<String>,
    pub requested_mode: String,
    pub mode: String,
    /// `loaded` | `none` | `disabled`
    pub shim: String,
    /// `full` | `partial` | `unavailable`
    pub env_coverage: String,
    pub complete: bool,
    pub invalidations: Vec<String>,
    pub counters: Counters,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TraceReport {
    pub schema: String,
    pub tool: ToolInfo,
    pub host: HostInfo,
    pub trace: TraceMeta,
    pub packages: Vec<PackageObservation>,
    /// SHA-256 over the canonical body, so two reports can be compared
    /// without diffing the whole file.
    pub digest: String,
}

pub fn tool_info() -> ToolInfo {
    ToolInfo {
        name: "obverse".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
    }
}

pub fn host_info() -> HostInfo {
    let uname = unsafe {
        let mut u: libc::utsname = std::mem::zeroed();
        if libc::uname(&mut u) == 0 {
            let release = std::ffi::CStr::from_ptr(u.release.as_ptr())
                .to_string_lossy()
                .into_owned();
            release
        } else {
            "unknown".to_string()
        }
    };
    let libc = if cfg!(target_env = "gnu") {
        "glibc"
    } else if cfg!(target_env = "musl") {
        "musl"
    } else {
        "unknown"
    };
    HostInfo {
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        libc: libc.to_string(),
        kernel: uname,
    }
}

pub struct AssembleInput<'a> {
    pub command: &'a [String],
    pub requested_mode: TraceMode,
    pub mode: TraceMode,
    pub shim_enabled: bool,
    pub stats: &'a TraceStats,
    pub packages: Vec<PackageObservation>,
    pub invalidations: Vec<String>,
}

pub fn env_coverage(packages: &[PackageObservation], shim_enabled: bool) -> String {
    if !shim_enabled {
        return "unavailable".to_string();
    }
    let mut full = 0usize;
    let mut partial = 0usize;
    for p in packages {
        match p.env_observable {
            Some(true) => full += 1,
            Some(false) => partial += 1,
            None => {}
        }
    }
    if full == 0 && partial == 0 {
        "unavailable".to_string()
    } else if partial == 0 {
        "full".to_string()
    } else if full == 0 {
        "unavailable".to_string()
    } else {
        "partial".to_string()
    }
}

pub fn assemble(input: AssembleInput<'_>) -> TraceReport {
    let stats = input.stats;
    let path_observations = input
        .packages
        .iter()
        .map(|p| (p.inputs.len() + p.outputs.len()) as u64)
        .sum();
    let env_names = input
        .packages
        .iter()
        .map(|p| p.env.len() as u64)
        .sum();
    let dropped = stats.dropped.load(Ordering::Relaxed);
    let mut invalidations = input.invalidations;
    if dropped > 0 && !invalidations.iter().any(|i| i == "dropped-events") {
        invalidations.push("dropped-events".to_string());
    }
    invalidations.sort();
    invalidations.dedup();

    let shim = if !input.shim_enabled {
        "disabled".to_string()
    } else if stats.shim_loaded.load(Ordering::Relaxed) > 0 {
        "loaded".to_string()
    } else {
        "none".to_string()
    };

    let mut report = TraceReport {
        schema: REPORT_SCHEMA.to_string(),
        tool: tool_info(),
        host: host_info(),
        trace: TraceMeta {
            command: input.command.to_vec(),
            requested_mode: input.requested_mode.as_str().to_string(),
            mode: input.mode.as_str().to_string(),
            shim,
            env_coverage: env_coverage(&input.packages, input.shim_enabled),
            complete: invalidations.is_empty(),
            invalidations,
            counters: Counters {
                processes: stats.processes.load(Ordering::Relaxed),
                events: stats.events.load(Ordering::Relaxed),
                dropped,
                packages: input.packages.len() as u64,
                path_observations,
                env_names,
                unattributed_events: stats.unattributed.load(Ordering::Relaxed),
            },
        },
        packages: input.packages,
        digest: String::new(),
    };
    report.trace.complete = report.trace.invalidations.is_empty()
        && report.trace.counters.dropped == 0;
    report.digest = digest_of(&report);
    report
}

/// Semantic view hashed into `digest`.
///
/// Counters (processes, events, dropped) and the kernel string are
/// deliberately excluded: they vary between two identical builds, while the
/// thing people actually compare — which package depended on which path — does
/// not. Two runs of the same inputs therefore produce the same digest.
#[derive(Serialize)]
struct DigestView<'a> {
    schema: &'a str,
    tool: &'a ToolInfo,
    host_os: &'a str,
    host_arch: &'a str,
    mode: &'a str,
    env_coverage: &'a str,
    complete: bool,
    invalidations: &'a [String],
    packages: &'a [PackageObservation],
}

/// Digest over the semantic body, excluding volatile counters.
pub fn digest_of(report: &TraceReport) -> String {
    let view = DigestView {
        schema: &report.schema,
        tool: &report.tool,
        host_os: &report.host.os,
        host_arch: &report.host.arch,
        mode: &report.trace.mode,
        env_coverage: &report.trace.env_coverage,
        complete: report.trace.complete,
        invalidations: &report.trace.invalidations,
        packages: &report.packages,
    };
    let bytes = serde_json::to_vec(&view).unwrap_or_default();
    crate::util::sha256_hex(&bytes)
}

pub fn to_canonical_json<T: Serialize>(value: &T) -> String {
    let mut s = serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".into());
    s.push('\n');
    s
}
