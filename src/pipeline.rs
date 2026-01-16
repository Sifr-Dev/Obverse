//! Wires the supervisor, the aggregator and the report together.

use crate::model::{Aggregator, Kind, Presence};
use crate::report::{self, TraceReport};
use crate::trace::{self, TraceConfig, TraceMode, Wire};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub struct PipelineOptions {
    pub command: Vec<OsString>,
    pub requested_mode: TraceMode,
    pub use_shim: bool,
    pub queue_capacity: usize,
    pub strict_queue: bool,
    pub max_paths_per_package: usize,
    pub scratch_root: Option<PathBuf>,
}

pub struct PipelineResult {
    pub report: TraceReport,
    pub exit_code: i32,
}

/// Where compiled shims and trace scratch files live.
pub fn cache_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("OBVERSE_CACHE_DIR") {
        return PathBuf::from(dir);
    }
    if let Some(x) = std::env::var_os("XDG_CACHE_HOME") {
        if !x.is_empty() {
            return PathBuf::from(x).join("obverse");
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        if !home.is_empty() {
            return PathBuf::from(home).join(".cache").join("obverse");
        }
    }
    std::env::temp_dir().join(format!("obverse-{}", unsafe { libc::getuid() }))
}

/// The shim is embedded in the binary and materialised on demand. Its name
/// carries the content digest, so an upgrade never races a running build.
pub fn extract_shim() -> io::Result<PathBuf> {
    static EMBEDDED: &[u8] = include_bytes!(env!("OBVERSE_SHIM_PATH"));
    if EMBEDDED.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "this build of obverse has no environment shim (it was compiled without a C compiler)",
        ));
    }
    let digest = crate::util::sha256_hex(EMBEDDED);
    let dir = cache_dir().join("shim");
    let path = dir.join(format!("libobverse_envshim-{}.so", &digest[..16]));
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() == EMBEDDED.len() as u64 {
            return Ok(path);
        }
    }
    std::fs::create_dir_all(&dir)?;
    crate::util::write_atomic(&path, EMBEDDED)?;
    let mut perms = std::fs::metadata(&path)?.permissions();
    use std::os::unix::fs::PermissionsExt;
    perms.set_mode(0o644);
    std::fs::set_permissions(&path, perms)?;
    Ok(path)
}

fn ingest(agg: &mut Aggregator, w: Wire) {
    match w {
        Wire::Path {
            pkg,
            kind,
            path,
            presence,
        } => match pkg {
            Some(key) => {
                agg.observe_path((*key).clone(), kind, &path, presence);
            }
            None => agg.note_unattributed(&path),
        },
        Wire::Env {
            pkg,
            name,
            presence,
            secure,
        } => agg.observe_env((*pkg).clone(), &name, presence, secure),
        Wire::Child { pkg, exe } => agg.observe_child((*pkg).clone(), &exe),
        Wire::BuildScript {
            pkg,
            manifest,
            out_dir,
        } => agg.note_build_script((*pkg).clone(), manifest.as_deref(), out_dir.as_deref()),
        Wire::EnvCoverage { pkg, loaded } => agg.set_env_observable((*pkg).clone(), loaded),
        Wire::Unattributed => agg.note_unattributed(Path::new("<unresolved>")),
    }
}

pub fn run(opts: PipelineOptions) -> Result<PipelineResult, Box<dyn std::error::Error>> {
    let scratch = match &opts.scratch_root {
        Some(p) => {
            std::fs::create_dir_all(p)?;
            p.clone()
        }
        None => {
            let p = cache_dir().join(format!("run-{}", std::process::id()));
            std::fs::create_dir_all(&p)?;
            p
        }
    };

    let shim = if opts.use_shim {
        match extract_shim() {
            Ok(p) => Some(p),
            Err(e) => {
                eprintln!("obverse: warning: environment shim unavailable: {e}");
                None
            }
        }
    } else {
        None
    };
    let env_log = scratch.join("env.log");
    let _ = std::fs::remove_file(&env_log);

    let cfg = TraceConfig {
        argv: opts.command.clone(),
        mode: opts.requested_mode,
        shim: shim.clone(),
        env_log: if shim.is_some() {
            Some(env_log.clone())
        } else {
            None
        },
        queue_capacity: opts.queue_capacity,
        strict_queue: opts.strict_queue,
    };

    let shared = Arc::new(Mutex::new(Aggregator::new(
        opts.max_paths_per_package.max(1024),
    )));
    let sink_state = Arc::clone(&shared);
    let outcome = trace::supervise(cfg, move |w| {
        let mut guard = sink_state.lock().unwrap();
        ingest(&mut guard, w);
    })?;

    let agg = std::mem::replace(
        &mut *shared.lock().unwrap(),
        Aggregator::new(0),
    );
    let invalidations = agg.invalidations.clone();
    let packages = agg.finish();

    let command: Vec<String> = opts
        .command
        .iter()
        .map(|c| c.to_string_lossy().into_owned())
        .collect();

    let report = report::assemble(report::AssembleInput {
        command: &command,
        requested_mode: opts.requested_mode,
        mode: outcome.mode,
        shim_enabled: shim.is_some(),
        stats: &outcome.stats,
        packages,
        invalidations,
    });

    if opts.scratch_root.is_none() {
        let _ = std::fs::remove_dir_all(&scratch);
    }

    Ok(PipelineResult {
        report,
        exit_code: outcome.exit_code,
    })
}

/// Does this package observation contain at least one path of `kind`?
pub fn observed(pkg: &crate::model::PackageObservation, kind: Kind) -> Vec<&str> {
    pkg.inputs
        .iter()
        .filter(|i| i.kind == kind)
        .map(|i| i.path.as_str())
        .collect()
}

/// Presence helper used by tests and by `check` diagnostics.
pub fn presence_of(pkg: &crate::model::PackageObservation, path: &str) -> Option<Presence> {
    pkg.inputs
        .iter()
        .find(|i| i.path == path)
        .map(|i| i.presence)
}
