//! Canonical observation model.
//!
//! Everything the supervisor sees is reduced to this small, fully ordered
//! vocabulary. Two rules drive the design:
//!
//! 1. **No values.** Events carry a path and an outcome, never file content,
//!    never environment values, never argv contents beyond the executable
//!    basename.
//! 2. **Deterministic.** Nothing here contains a pid, a timestamp or an
//!    address, so identical inputs always serialise to identical bytes and
//!    therefore to an identical digest.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// What a process did with a path. Ordered so reports are stable.
///
/// Only `Read`, `Probe`, `Enumerate` and `Readlink` reach a report as inputs,
/// and only `Write` as an output. `Exec` and `Chdir` label an event inside the
/// supervisor: an exec surfaces as a child executable basename and a chdir
/// only re-anchors later relative paths, so neither is a per-path dependency.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Opened for reading (`open*` without `O_WRONLY`/`O_RDWR`/`O_CREAT`).
    Read,
    /// Existence/permission question: `stat`, `lstat`, `access`, `O_PATH`, and
    /// a directory opened for reading, whose content needs `getdents64`.
    Probe,
    /// Directory listing: `getdents64`.
    Enumerate,
    /// Symlink target read: `readlink*`.
    Readlink,
    /// Opened for writing / created / renamed / removed.
    Write,
    /// A descendant process was executed.
    Exec,
    /// Working directory change.
    Chdir,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Read => "read",
            Kind::Probe => "probe",
            Kind::Enumerate => "enumerate",
            Kind::Readlink => "readlink",
            Kind::Write => "write",
            Kind::Exec => "exec",
            Kind::Chdir => "chdir",
        }
    }

    /// Does this observation make the build script's *output* depend on the
    /// path? Writes, exec and chdir do not.
    pub fn is_input(self) -> bool {
        matches!(
            self,
            Kind::Read | Kind::Probe | Kind::Enumerate | Kind::Readlink
        )
    }

    pub fn is_strong_input(self) -> bool {
        matches!(self, Kind::Read | Kind::Enumerate | Kind::Readlink)
    }
}

/// Whether the object existed when it was touched.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Presence {
    Present,
    Absent,
    /// Both outcomes were observed (the script created it, or raced).
    Mixed,
    /// The call's outcome could not be determined (interrupted syscall).
    Unknown,
}

impl Presence {
    fn merge(self, other: Presence) -> Presence {
        use Presence::*;
        match (self, other) {
            (Mixed, _) | (_, Mixed) => Mixed,
            (Unknown, x) | (x, Unknown) => x,
            (Present, Present) => Present,
            (Absent, Absent) => Absent,
            _ => Mixed,
        }
    }
}

/// One distinct (package, kind, path) observation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathObservation {
    pub path: String,
    pub kind: Kind,
    pub presence: Presence,
    pub hits: u64,
}

/// One distinct (package, env var) observation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvObservation {
    pub name: String,
    pub presence: Presence,
    pub secure: bool,
    pub hits: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counter {
    pub name: String,
    pub hits: u64,
}

/// Everything observed on behalf of one Cargo package.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PackageObservation {
    pub name: String,
    pub manifest_dir: Option<String>,
    /// `OUT_DIR` of the build script, used to separate self-generated files
    /// from real inputs.
    pub out_dir: Option<String>,
    /// Whether the LD_PRELOAD shim was mapped into this package's build
    /// scripts. `None` means no build script ran for this package.
    pub env_observable: Option<bool>,
    /// Executable basenames run by this package's build scripts.
    pub children: Vec<Counter>,
    pub build_script_runs: u64,
    pub inputs: Vec<PathObservation>,
    pub outputs: Vec<PathObservation>,
    pub env: Vec<EnvObservation>,
}

impl PackageObservation {
    pub fn new(name: String) -> Self {
        Self {
            name,
            manifest_dir: None,
            out_dir: None,
            env_observable: None,
            children: Vec::new(),
            build_script_runs: 0,
            inputs: Vec::new(),
            outputs: Vec::new(),
            env: Vec::new(),
        }
    }

    pub fn input_paths(&self) -> impl Iterator<Item = &PathObservation> {
        self.inputs.iter()
    }

    /// Distinct paths observed as inputs, ignoring kind.
    pub fn distinct_input_paths(&self) -> Vec<&str> {
        let mut v: Vec<&str> = self.inputs.iter().map(|i| i.path.as_str()).collect();
        v.sort_unstable();
        v.dedup();
        v
    }
}

/// Key used to separate packages that share a name but not a directory
/// (path dependencies vendored twice, workspace members moved around).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PackageKey {
    pub name: String,
    pub manifest_dir: Option<PathBuf>,
}

impl PackageKey {
    pub fn new(name: impl Into<String>, manifest_dir: Option<PathBuf>) -> Self {
        Self {
            name: name.into(),
            manifest_dir,
        }
    }

    pub fn display_name(&self) -> &str {
        &self.name
    }
}

/// Aggregated, bounded, deterministic state built from a live event stream.
///
/// Memory is bounded by construction: paths are deduplicated into maps and the
/// number of distinct paths per package is capped. When the cap is hit the
/// aggregator records an explicit invalidation instead of growing or silently
/// dropping data.
#[derive(Debug)]
pub struct Aggregator {
    packages: BTreeMap<PackageKey, PackageObservation>,
    env_only: BTreeMap<PackageKey, Vec<EnvObservation>>,
    max_paths_per_package: usize,
    max_env_per_package: usize,
    max_children_per_package: usize,

    pub events: u64,
    pub dropped: u64,
    pub invalidations: Vec<String>,
    pub processes_seen: u64,
    pub unattributed_events: u64,
    pub unattributed_paths: BTreeMap<String, u64>,
}

impl Aggregator {
    pub fn new(max_paths_per_package: usize) -> Self {
        Self {
            packages: BTreeMap::new(),
            env_only: BTreeMap::new(),
            max_paths_per_package,
            max_env_per_package: 8192,
            max_children_per_package: 64,
            events: 0,
            dropped: 0,
            invalidations: Vec::new(),
            processes_seen: 0,
            unattributed_events: 0,
            unattributed_paths: BTreeMap::new(),
        }
    }

    pub fn observe_path(
        &mut self,
        key: PackageKey,
        kind: Kind,
        path: &Path,
        presence: Presence,
    ) -> bool {
        if !kind.is_input() && kind != Kind::Write {
            return true;
        }
        let path_s = path.to_string_lossy().into_owned();
        let entry = self
            .packages
            .entry(key)
            .or_insert_with(|| PackageObservation::new(String::new()));

        let bucket = if kind == Kind::Write {
            &mut entry.outputs
        } else {
            &mut entry.inputs
        };

        if bucket.len() >= self.max_paths_per_package {
            if !self.invalidations.iter().any(|i| i == "distinct-path-cap") {
                self.invalidations.push("distinct-path-cap".to_string());
            }
            return false;
        }

        match bucket
            .iter_mut()
            .find(|o| o.path == path_s && o.kind == kind)
        {
            Some(found) => {
                found.presence = found.presence.merge(presence);
                found.hits += 1;
            }
            None => bucket.push(PathObservation {
                path: path_s,
                kind,
                presence,
                hits: 1,
            }),
        }
        true
    }

    pub fn observe_env(&mut self, key: PackageKey, name: &str, presence: Presence, secure: bool) {
        let list = self.env_only.entry(key).or_default();
        if list.len() >= self.max_env_per_package {
            if !self.invalidations.iter().any(|i| i == "env-name-cap") {
                self.invalidations.push("env-name-cap".to_string());
            }
            return;
        }
        match list.iter_mut().find(|e| e.name == name) {
            Some(found) => {
                found.presence = found.presence.merge(presence);
                found.secure |= secure;
                found.hits += 1;
            }
            None => list.push(EnvObservation {
                name: name.to_string(),
                presence,
                secure,
                hits: 1,
            }),
        }
    }

    pub fn observe_child(&mut self, key: PackageKey, exe: &str) {
        let entry = self
            .packages
            .entry(key)
            .or_insert_with(|| PackageObservation::new(String::new()));
        if entry.children.len() >= self.max_children_per_package {
            return;
        }
        match entry.children.iter_mut().find(|c| c.name == exe) {
            Some(c) => c.hits += 1,
            None => entry.children.push(Counter {
                name: exe.to_string(),
                hits: 1,
            }),
        }
    }

    pub fn note_build_script(
        &mut self,
        key: PackageKey,
        manifest_dir: Option<&Path>,
        out_dir: Option<&Path>,
    ) {
        let entry = self
            .packages
            .entry(key)
            .or_insert_with(|| PackageObservation::new(String::new()));
        entry.build_script_runs += 1;
        if entry.manifest_dir.is_none() {
            if let Some(dir) = manifest_dir {
                entry.manifest_dir = Some(dir.to_string_lossy().into_owned());
            }
        }
        if entry.out_dir.is_none() {
            if let Some(dir) = out_dir {
                entry.out_dir = Some(dir.to_string_lossy().into_owned());
            }
        }
    }

    /// Record whether the environment shim was actually mapped into this
    /// package's build scripts. Called once per package after the trace.
    pub fn set_env_observable(&mut self, key: PackageKey, loaded: bool) {
        let entry = self
            .packages
            .entry(key)
            .or_insert_with(|| PackageObservation::new(String::new()));
        entry.env_observable = Some(loaded);
    }

    pub fn note_unattributed(&mut self, path: &Path) {
        self.unattributed_events += 1;
        if self.unattributed_paths.len() < 4096 {
            *self
                .unattributed_paths
                .entry(path.to_string_lossy().into_owned())
                .or_insert(0) += 1;
        }
    }

    pub fn note_dropped(&mut self, n: u64) {
        self.dropped += n;
        if !self.invalidations.iter().any(|i| i == "dropped-events") {
            self.invalidations.push("dropped-events".to_string());
        }
    }

    pub fn note_invalidation(&mut self, reason: &str) {
        if !self.invalidations.iter().any(|i| i == reason) {
            self.invalidations.push(reason.to_string());
        }
    }

    /// Finish aggregation into a deterministic, sorted report body.
    pub fn finish(mut self) -> Vec<PackageObservation> {
        self.finish_inner()
    }

    fn finish_inner(&mut self) -> Vec<PackageObservation> {
        for (key, env) in std::mem::take(&mut self.env_only) {
            let entry = self
                .packages
                .entry(key)
                .or_insert_with(|| PackageObservation::new(String::new()));
            entry.env = env;
        }
        let packages = std::mem::take(&mut self.packages);
        let mut out: Vec<PackageObservation> = packages
            .into_iter()
            .map(|(key, mut pkg)| {
                if pkg.name.is_empty() {
                    pkg.name = key.display_name().to_string();
                }
                // Stable, content-derived ordering.
                pkg.inputs
                    .sort_by(|a, b| a.path.cmp(&b.path).then_with(|| a.kind.cmp(&b.kind)));
                pkg.outputs.sort_by(|a, b| a.path.cmp(&b.path));
                pkg.env.sort_by(|a, b| a.name.cmp(&b.name));
                pkg.children.sort_by(|a, b| a.name.cmp(&b.name));
                pkg
            })
            .collect();
        out.sort_by(|a, b| {
            a.name
                .cmp(&b.name)
                .then_with(|| a.manifest_dir.cmp(&b.manifest_dir))
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(name: &str) -> PackageKey {
        PackageKey::new(name, Some(PathBuf::from(format!("/w/{name}"))))
    }

    #[test]
    fn dedupes_and_merges_presence() {
        let mut agg = Aggregator::new(16);
        agg.observe_path(
            key("a"),
            Kind::Read,
            Path::new("/w/a/in.txt"),
            Presence::Absent,
        );
        agg.observe_path(
            key("a"),
            Kind::Read,
            Path::new("/w/a/in.txt"),
            Presence::Present,
        );
        let pkgs = agg.finish();
        assert_eq!(pkgs.len(), 1);
        assert_eq!(pkgs[0].inputs.len(), 1);
        assert_eq!(pkgs[0].inputs[0].presence, Presence::Mixed);
        assert_eq!(pkgs[0].inputs[0].hits, 2);
    }

    #[test]
    fn path_cap_invalidates() {
        let mut agg = Aggregator::new(2);
        for i in 0..10 {
            agg.observe_path(
                key("a"),
                Kind::Read,
                Path::new(&format!("/w/a/{i}")),
                Presence::Present,
            );
        }
        assert!(agg.invalidations.iter().any(|i| i == "distinct-path-cap"));
        assert_eq!(agg.finish()[0].inputs.len(), 2);
    }

    #[test]
    fn writes_go_to_outputs_not_inputs() {
        let mut agg = Aggregator::new(16);
        agg.observe_path(
            key("a"),
            Kind::Write,
            Path::new("/w/a/out"),
            Presence::Present,
        );
        let pkgs = agg.finish();
        assert!(pkgs[0].inputs.is_empty());
        assert_eq!(pkgs[0].outputs.len(), 1);
    }

    #[test]
    fn serialization_is_deterministic() {
        let mut agg = Aggregator::new(64);
        for p in ["/b", "/a", "/c"] {
            agg.observe_path(key("pkg"), Kind::Read, Path::new(p), Presence::Present);
        }
        let pkgs = agg.finish();
        let a = serde_json::to_string(&pkgs).unwrap();
        assert!(a.find("/a").unwrap() < a.find("/b").unwrap());
        let b = serde_json::to_string(&pkgs).unwrap();
        assert_eq!(a, b);
    }
}
