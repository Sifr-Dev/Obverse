//! Linux x86_64 ptrace supervisor.
//!
//! Design notes that matter for correctness:
//!
//! * **seccomp first.** The child installs a BPF filter (see [`bpf`]) that
//!   traps only file/exec/cwd syscalls, so idle syscalls cost nothing. If the
//!   filter cannot be installed we fall back to full `PTRACE_SYSCALL` tracing
//!   and record `trace_mode: syscall` honestly.
//! * **Dirfds are resolved through `/proc/<pid>/fd/<n>`.** A build script that
//!   opens a directory and then stats `./x` relative to that fd is a real,
//!   common pattern; guessing from the cwd would silently mis-attribute.
//! * **Attribution is by `CARGO_PKG_*` identity.** A process is attributed to
//!   a package only when it is a build script (`build-script-build`) or a
//!   descendant of one. `rustc` also carries `CARGO_PKG_NAME`, so attributing
//!   on the environment alone would smear rustc's reads across packages.
//! * **Bounded queue, explicit invalidation.** Events cross a bounded channel;
//!   on overflow the supervisor counts the dropped events and marks the report
//!   incomplete instead of growing without limit or lying.

pub mod bpf;

use crate::model::{Kind, PackageKey, Presence};
use std::collections::HashMap;
use std::ffi::{CString, OsStr, OsString};
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::sync::Arc;

const WALL: libc::c_int = 0x4000_0000;
const AT_FDCWD: i32 = -100;
const MAX_PATH_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TraceMode {
    /// Try seccomp, fall back to full syscall tracing.
    Auto,
    /// Require seccomp, error out if unavailable.
    Seccomp,
    /// Full `PTRACE_SYSCALL` tracing.
    Syscall,
}

impl TraceMode {
    pub fn as_str(self) -> &'static str {
        match self {
            TraceMode::Auto => "auto",
            TraceMode::Seccomp => "seccomp",
            TraceMode::Syscall => "syscall",
        }
    }
}

/// Everything a build script did, reduced to value-free observations.
#[derive(Debug)]
pub enum Wire {
    Path {
        pkg: Option<Arc<PackageKey>>,
        kind: Kind,
        path: Arc<Path>,
        presence: Presence,
    },
    Env {
        pkg: Arc<PackageKey>,
        name: Box<str>,
        presence: Presence,
        secure: bool,
    },
    Child {
        pkg: Arc<PackageKey>,
        exe: Box<str>,
    },
    BuildScript {
        pkg: Arc<PackageKey>,
        manifest: Option<Arc<Path>>,
        out_dir: Option<Arc<Path>>,
    },
    /// Whether the LD_PRELOAD shim was mapped into a package's build scripts.
    EnvCoverage {
        pkg: Arc<PackageKey>,
        loaded: bool,
    },
    Unattributed,
}

#[derive(Debug, Default)]
pub struct TraceStats {
    pub events: AtomicU64,
    pub dropped: AtomicU64,
    pub processes: AtomicU64,
    pub ptrace_errors: AtomicU64,
    pub max_queue_depth: AtomicU64,
    pub seccomp_active: AtomicBool,
    /// Build-script processes that loaded the shim, and those that did not.
    pub shim_loaded: AtomicU64,
    pub shim_missing: AtomicU64,
    pub unattributed: AtomicU64,
}

pub struct TraceConfig {
    pub argv: Vec<OsString>,
    pub mode: TraceMode,
    pub shim: Option<PathBuf>,
    pub env_log: Option<PathBuf>,
    pub queue_capacity: usize,
    pub strict_queue: bool,
}

pub struct TraceOutcome {
    pub exit_code: i32,
    pub mode: TraceMode,
    pub seccomp_active: bool,
    pub stats: Arc<TraceStats>,
}

/// Run `argv` under supervision, streaming [`Wire`] values to `sink` on a
/// dedicated consumer thread.
pub fn supervise<F>(cfg: TraceConfig, sink: F) -> io::Result<TraceOutcome>
where
    F: FnMut(Wire) + Send + 'static,
{
    let stats = Arc::new(TraceStats::default());
    let capacity = cfg.queue_capacity.max(1);
    let (tx, rx) = sync_channel::<Wire>(capacity);

    let consumer_stats = Arc::clone(&stats);
    let consumer = std::thread::spawn(move || {
        let mut sink = sink;
        let mut depth = 0u64;
        for item in rx {
            depth += 1;
            sink(item);
            if depth % 4096 == 0 {
                consumer_stats
                    .max_queue_depth
                    .fetch_max(capacity as u64, Ordering::Relaxed);
            }
        }
    });

    let mut supervisor = Supervisor {
        stats: Arc::clone(&stats),
        tx,
        strict: cfg.strict_queue,
        mode: cfg.mode,
        procs: HashMap::new(),
        pending: HashMap::new(),
        cwd_cache: HashMap::new(),
        keys: HashMap::new(),
        pid_pkg: HashMap::new(),
        env_log: cfg.env_log.clone(),
        scratch: scratch_dir(cfg.env_log.as_deref()),
        main_pid: -1,
        exit_code: -1,
    };

    let result = supervisor.run(cfg);

    // Always close the queue and join the consumer so the caller observes a
    // complete aggregation, even when tracing failed.
    supervisor.shutdown();
    let _ = consumer.join();

    let mut outcome = result?;
    outcome.stats = stats;
    Ok(outcome)
}

/// Directory holding this run's instrumentation files, derived from the
/// environment log location.
fn scratch_dir(env_log: Option<&Path>) -> Option<PathBuf> {
    env_log.and_then(|p| p.parent()).map(Path::to_path_buf)
}

/// True when `path` is one of Obverse's own instrumentation files.
fn is_instrumentation_path(scratch: Option<&Path>, path: &Path) -> bool {
    scratch
        .map(|root| crate::util::is_within(root, path))
        .unwrap_or(false)
}

struct Identity {
    pkg: Option<Arc<PackageKey>>,
    manifest: Option<Arc<Path>>,
    out_dir: Option<Arc<Path>>,
    exe: String,
    /// This process *is* a build script.
    is_build_script: bool,
    /// This process is a build script or a descendant of one.
    build_script_root: bool,
    shim_loaded: bool,
    reported: bool,
}

impl Identity {
    fn anonymous() -> Self {
        Self {
            pkg: None,
            manifest: None,
            out_dir: None,
            exe: String::new(),
            is_build_script: false,
            build_script_root: false,
            shim_loaded: false,
            reported: false,
        }
    }
}

#[derive(Default)]
struct Pending {
    nr: i64,
    obs: Vec<(Kind, PathBuf)>,
    cwd_change: bool,
}

struct Supervisor {
    stats: Arc<TraceStats>,
    tx: SyncSender<Wire>,
    strict: bool,
    mode: TraceMode,
    procs: HashMap<i32, Identity>,
    pending: HashMap<i32, Pending>,
    cwd_cache: HashMap<i32, PathBuf>,
    keys: HashMap<(String, Option<PathBuf>), Arc<PackageKey>>,
    /// pid -> package, kept after the process exits so the environment log can
    /// still be attributed.
    pid_pkg: HashMap<i32, Arc<PackageKey>>,
    env_log: Option<PathBuf>,
    /// Obverse's own per-run directory. Activity there belongs to the
    /// instrumentation, not to the build.
    scratch: Option<PathBuf>,
    main_pid: i32,
    exit_code: i32,
}

impl Supervisor {
    fn send(&mut self, w: Wire) {
        match self.tx.try_send(w) {
            Ok(()) => {
                self.stats.events.fetch_add(1, Ordering::Relaxed);
            }
            Err(TrySendError::Full(w)) => {
                if self.strict {
                    // Backpressure: correctness over throughput.
                    let _ = self.tx.send(w);
                    self.stats.events.fetch_add(1, Ordering::Relaxed);
                } else {
                    self.stats.dropped.fetch_add(1, Ordering::Relaxed);
                }
            }
            Err(TrySendError::Disconnected(_)) => {
                self.stats.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    fn shutdown(&mut self) {
        // Replace the sender with a disconnected one so the consumer's
        // iterator terminates.
        let (tx, _rx) = sync_channel(1);
        let old = std::mem::replace(&mut self.tx, tx);
        drop(old);
    }

    fn run(&mut self, cfg: TraceConfig) -> io::Result<TraceOutcome> {
        let (filter, argv, envp) = prepare(&cfg)?;

        let mut pipe_fds = [0 as libc::c_int; 2];
        if unsafe { libc::pipe2(pipe_fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            return Err(io::Error::last_os_error());
        }

        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return Err(io::Error::last_os_error());
        }

        if pid == 0 {
            child_main(&cfg, &filter, &argv, &envp, pipe_fds);
            // unreachable
        }

        self.main_pid = pid;
        unsafe {
            libc::close(pipe_fds[1]);
        }

        let mut trace_mode = self.mode;
        let mut seccomp_active = false;

        // Stop 1: TRACEME rendezvous.
        let mut status: libc::c_int = 0;
        if unsafe { libc::waitpid(pid, &mut status, 0) } < 0 {
            unsafe { libc::close(pipe_fds[0]) };
            return Err(io::Error::last_os_error());
        }
        if !libc::WIFSTOPPED(status) {
            unsafe { libc::close(pipe_fds[0]) };
            return Err(io::Error::other("child did not stop after PTRACE_TRACEME"));
        }

        let options = (libc::PTRACE_O_TRACEFORK
            | libc::PTRACE_O_TRACEVFORK
            | libc::PTRACE_O_TRACECLONE
            | libc::PTRACE_O_TRACEEXEC
            | libc::PTRACE_O_TRACESECCOMP
            | libc::PTRACE_O_EXITKILL) as libc::c_ulong;
        let rc = unsafe { libc::ptrace(libc::PTRACE_SETOPTIONS, pid, 0, options) };
        if rc != 0 {
            // Older kernels may not know TRACESECCOMP; retry without it.
            let fallback = (libc::PTRACE_O_TRACEFORK
                | libc::PTRACE_O_TRACEVFORK
                | libc::PTRACE_O_TRACECLONE
                | libc::PTRACE_O_TRACEEXEC
                | libc::PTRACE_O_EXITKILL) as libc::c_ulong;
            let rc2 = unsafe { libc::ptrace(libc::PTRACE_SETOPTIONS, pid, 0, fallback) };
            if rc2 != 0 {
                unsafe {
                    libc::close(pipe_fds[0]);
                    libc::kill(pid, libc::SIGKILL);
                }
                return Err(io::Error::other(
                    "PTRACE_SETOPTIONS failed (is ptrace blocked by Yama or a container?).",
                ));
            }
            trace_mode = TraceMode::Syscall;
        }

        // Let the child finish its pre-exec setup.
        resume(pid, libc::PTRACE_CONT, 0);
        if unsafe { libc::waitpid(pid, &mut status, 0) } < 0 {
            unsafe { libc::close(pipe_fds[0]) };
            return Err(io::Error::last_os_error());
        }

        // Read the seccomp setup result the child wrote before its second stop.
        let mut byte = [1u8; 1];
        let n = unsafe { libc::read(pipe_fds[0], byte.as_mut_ptr() as *mut libc::c_void, 1) };
        unsafe { libc::close(pipe_fds[0]) };

        let seccomp_ok = n == 1 && byte[0] == 0;
        if trace_mode == TraceMode::Seccomp && !seccomp_ok {
            unsafe { libc::kill(pid, libc::SIGKILL) };
            return Err(io::Error::other(
                "seccomp tracing was requested but the filter could not be installed",
            ));
        }
        if seccomp_ok && trace_mode != TraceMode::Syscall {
            seccomp_active = true;
            trace_mode = TraceMode::Seccomp;
        } else {
            trace_mode = TraceMode::Syscall;
        }
        self.stats
            .seccomp_active
            .store(seccomp_active, Ordering::Relaxed);

        if seccomp_active {
            resume(pid, libc::PTRACE_CONT, 0);
        } else {
            resume(pid, libc::PTRACE_SYSCALL, 0);
        }

        self.loop_until_done()?;
        self.flush_env_log();

        if self.exit_code < 0 {
            self.exit_code = 1;
        }

        Ok(TraceOutcome {
            exit_code: self.exit_code,
            mode: trace_mode,
            seccomp_active,
            stats: Arc::clone(&self.stats),
        })
    }

    fn loop_until_done(&mut self) -> io::Result<()> {
        loop {
            let mut status: libc::c_int = 0;
            let pid = unsafe { libc::waitpid(-1, &mut status, WALL) };
            if pid < 0 {
                let err = io::Error::last_os_error();
                match err.raw_os_error() {
                    Some(libc::EINTR) => continue,
                    Some(libc::ECHILD) => break,
                    _ => {
                        self.stats.ptrace_errors.fetch_add(1, Ordering::Relaxed);
                        return Err(err);
                    }
                }
            }

            if libc::WIFEXITED(status) {
                let code = libc::WEXITSTATUS(status);
                if pid == self.main_pid {
                    self.exit_code = code;
                }
                self.on_exit(pid);
                continue;
            }
            if libc::WIFSIGNALED(status) {
                let sig = libc::WTERMSIG(status);
                if pid == self.main_pid {
                    self.exit_code = 128 + sig;
                }
                self.on_exit(pid);
                continue;
            }
            if !libc::WIFSTOPPED(status) {
                continue;
            }

            let sig = libc::WSTOPSIG(status);
            let event = (status >> 16) as libc::c_int;

            if sig == libc::SIGTRAP && event != 0 {
                match event {
                    libc::PTRACE_EVENT_FORK
                    | libc::PTRACE_EVENT_VFORK
                    | libc::PTRACE_EVENT_CLONE => {
                        let mut msg: libc::c_ulong = 0;
                        unsafe {
                            libc::ptrace(
                                libc::PTRACE_GETEVENTMSG,
                                pid,
                                0,
                                &mut msg as *mut libc::c_ulong,
                            );
                        }
                        let child = msg as i32;
                        if child > 0 {
                            self.inherit(pid, child);
                            resume(child, libc::PTRACE_CONT, 0);
                        }
                        resume(pid, self.cont_op(), 0);
                    }
                    libc::PTRACE_EVENT_EXEC => {
                        let mut msg: libc::c_ulong = 0;
                        unsafe {
                            libc::ptrace(
                                libc::PTRACE_GETEVENTMSG,
                                pid,
                                0,
                                &mut msg as *mut libc::c_ulong,
                            );
                        }
                        let old = msg as i32;
                        if old > 0 && old != pid {
                            if let Some(id) = self.procs.remove(&old) {
                                self.procs.insert(pid, id);
                            }
                            if let Some(p) = self.pending.remove(&old) {
                                self.pending.insert(pid, p);
                            }
                        }
                        // Complete the exec here rather than at a syscall exit
                        // stop: a successful execve never returns, so the
                        // observation built at entry has no exit stop to be
                        // completed by. The ptrace event fires for every
                        // completed exec, including the one a shell performs
                        // after its own PATH search.
                        self.finish_exec(pid);
                        self.refresh_identity(pid);
                        resume(pid, self.cont_op_after_stop(), 0);
                    }
                    libc::PTRACE_EVENT_SECCOMP => {
                        let regs = match getregs(pid) {
                            Some(r) => r,
                            None => {
                                resume(pid, libc::PTRACE_CONT, 0);
                                continue;
                            }
                        };
                        let pending = self.build_pending(pid, &regs);
                        self.pending.insert(pid, pending);
                        // One extra stop to learn the syscall result.
                        resume(pid, libc::PTRACE_SYSCALL, 0);
                    }
                    libc::PTRACE_EVENT_EXIT => {
                        resume(pid, libc::PTRACE_CONT, 0);
                    }
                    _ => {
                        resume(pid, libc::PTRACE_CONT, 0);
                    }
                }
                continue;
            }

            if sig == libc::SIGTRAP {
                // Syscall stop: seccomp mode uses it for the exit half, full
                // mode for both halves.
                self.on_syscall_stop(pid);
                continue;
            }

            // Signal delivery or group-stop. Never swallow a real signal.
            let deliver = if sig == libc::SIGSTOP || sig == libc::SIGTRAP {
                0
            } else {
                sig
            };
            resume(pid, self.cont_op(), deliver);
        }
        Ok(())
    }

    fn cont_op(&self) -> libc::c_uint {
        if self.stats.seccomp_active.load(Ordering::Relaxed) {
            libc::PTRACE_CONT
        } else {
            libc::PTRACE_SYSCALL
        }
    }

    fn cont_op_after_stop(&self) -> libc::c_uint {
        self.cont_op()
    }

    /// Attribute the shim's environment-name log to packages now that the
    /// process table is complete. Only names and presence leave this function.
    fn flush_env_log(&mut self) {
        let Some(path) = self.env_log_path().cloned() else {
            return;
        };
        let Ok(log) = parse_env_log(&path) else {
            return;
        };
        // The shim writes a banner from every process that loaded it, so
        // coverage is observed rather than inferred from /proc/<pid>/maps
        // (which is empty before the dynamic loader has run).
        let mut loaded_pkgs: std::collections::BTreeSet<i32> = std::collections::BTreeSet::new();
        for pid in &log.banners {
            if self.pid_pkg.contains_key(pid) {
                loaded_pkgs.insert(*pid);
            }
        }
        let mut reported: std::collections::BTreeMap<String, bool> = Default::default();
        for (pid, pkg) in self.pid_pkg.clone() {
            let loaded = loaded_pkgs.contains(&pid);
            let name = pkg.display_name().to_string();
            match reported.get(&name) {
                Some(true) => {}
                _ => {
                    reported.insert(name, loaded);
                }
            }
        }
        for (name, loaded) in reported {
            if let Some((_, pkg)) = self.pid_pkg.iter().find(|(_, p)| p.display_name() == name) {
                let key = pkg.clone();
                if loaded {
                    self.stats.shim_loaded.fetch_add(1, Ordering::Relaxed);
                } else {
                    self.stats.shim_missing.fetch_add(1, Ordering::Relaxed);
                }
                self.send(Wire::EnvCoverage { pkg: key, loaded });
            }
        }
        for (pid, name, present, secure) in log.records {
            let Some(pkg) = self.pid_pkg.get(&pid).cloned() else {
                continue;
            };
            self.send(Wire::Env {
                pkg,
                name: name.into_boxed_str(),
                presence: if present {
                    Presence::Present
                } else {
                    Presence::Absent
                },
                secure,
            });
        }
    }

    fn env_log_path(&self) -> Option<&PathBuf> {
        self.env_log.as_ref()
    }

    fn on_syscall_stop(&mut self, pid: i32) {
        let regs = match getregs(pid) {
            Some(r) => r,
            None => {
                resume(pid, self.cont_op(), 0);
                return;
            }
        };

        let seccomp = self.stats.seccomp_active.load(Ordering::Relaxed);
        if seccomp {
            // A syscall stop in seccomp mode can only be the exit half we asked
            // for.
            let pending = self.pending.remove(&pid).unwrap_or_default();
            self.finish_pending(pid, pending, &regs);
            resume(pid, libc::PTRACE_CONT, 0);
            return;
        }

        // Full syscall tracing: the kernel marks entry with rax = -ENOSYS.
        let at_entry = (regs.rax as i64) == -libc::ENOSYS as i64;
        if at_entry {
            let pending = self.build_pending(pid, &regs);
            self.pending.insert(pid, pending);
            resume(pid, libc::PTRACE_SYSCALL, 0);
        } else {
            let pending = self.pending.remove(&pid).unwrap_or_default();
            self.finish_pending(pid, pending, &regs);
            resume(pid, libc::PTRACE_SYSCALL, 0);
        }
    }

    fn inherit(&mut self, parent: i32, child: i32) {
        let ident = match self.procs.get(&parent) {
            Some(p) => Identity {
                pkg: p.pkg.clone(),
                manifest: p.manifest.clone(),
                out_dir: p.out_dir.clone(),
                exe: p.exe.clone(),
                is_build_script: false,
                build_script_root: p.build_script_root,
                shim_loaded: p.shim_loaded,
                reported: true,
            },
            None => Identity::anonymous(),
        };
        if let Some(pkg) = ident.pkg.clone() {
            self.pid_pkg.insert(child, pkg);
        }
        self.procs.insert(child, ident);
        self.stats.processes.fetch_add(1, Ordering::Relaxed);
    }

    fn on_exit(&mut self, pid: i32) {
        self.maybe_report(pid);
        self.procs.remove(&pid);
        self.pending.remove(&pid);
        self.cwd_cache.remove(&pid);
    }

    fn key_for(&mut self, name: &str, manifest: Option<PathBuf>) -> Arc<PackageKey> {
        self.keys
            .entry((name.to_string(), manifest.clone()))
            .or_insert_with(|| Arc::new(PackageKey::new(name, manifest)))
            .clone()
    }

    fn refresh_identity(&mut self, pid: i32) {
        let exe_path = std::fs::read_link(format!("/proc/{pid}/exe")).ok();
        let exe = exe_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| comm(pid));
        let is_build_script = exe == "build-script-build" || exe.starts_with("build_script_build");
        let env = read_environ(pid);
        let pkg_name = env.get("CARGO_PKG_NAME").cloned();
        let manifest = env.get("CARGO_MANIFEST_DIR").map(PathBuf::from);
        let out_dir = env.get("OUT_DIR").map(PathBuf::from);
        // At PTRACE_EVENT_EXEC the dynamic loader has not run yet, so the
        // preloaded shim is not mapped. Detection is deferred to the first
        // observed syscall (see `maybe_report`).
        let shim_loaded = false;

        let build_script_root = is_build_script
            || self
                .procs
                .get(&pid)
                .map(|p| p.build_script_root)
                .unwrap_or(false);
        let pkg = match (&pkg_name, build_script_root) {
            (Some(name), true) => Some(self.key_for(name, manifest.clone())),
            _ => None,
        };
        let ident = Identity {
            pkg: pkg.clone(),
            manifest: manifest.map(Arc::from),
            out_dir: out_dir.map(Arc::from),
            exe,
            is_build_script,
            build_script_root,
            shim_loaded,
            reported: false,
        };
        if let Some(key) = pkg {
            self.pid_pkg.insert(pid, key);
        }
        self.procs.insert(pid, ident);
        // Deliberately not reported here: ld.so has not run yet, so shim
        // detection would be a false negative. See `maybe_report`.
    }

    /// Report a build script once, using freshly observed shim state. The
    /// first syscall of a process happens after ld.so has finished, which is
    /// the earliest point where `/proc/<pid>/maps` is meaningful.
    fn maybe_report(&mut self, pid: i32) {
        let (is_bs, already) = match self.procs.get(&pid) {
            Some(i) => (i.is_build_script, i.reported),
            None => return,
        };
        if !is_bs || already {
            return;
        }
        self.report_process(pid);
    }

    fn report_process(&mut self, pid: i32) {
        let (pkg, manifest, out_dir, is_bs, already) = match self.procs.get(&pid) {
            Some(i) => (
                i.pkg.clone(),
                i.manifest.clone(),
                i.out_dir.clone(),
                i.is_build_script,
                i.reported,
            ),
            None => return,
        };
        if already || !is_bs {
            return;
        }
        if let Some(key) = pkg.clone() {
            self.send(Wire::BuildScript {
                pkg: key,
                manifest,
                out_dir,
            });
        }
        if let Some(i) = self.procs.get_mut(&pid) {
            i.reported = true;
        }
    }

    /// Emit the child executable a package ran, from the path the process
    /// passed to `execve`. The path as requested is reported, not the inode
    /// `/proc/<pid>/exe` points at: `/usr/bin/sh` is a symlink to `bash` on
    /// most systems, and the report should say what the build script ran.
    ///
    /// Called from the `PTRACE_EVENT_EXEC` handler, where the exec has
    /// certainly happened. A failed `execve` produces no event and no child.
    fn finish_exec(&mut self, pid: i32) {
        let pending = self.pending.remove(&pid).unwrap_or_default();
        let requested = pending
            .obs
            .iter()
            .find(|(kind, _)| *kind == Kind::Exec)
            .and_then(|(_, path)| path.file_name())
            .map(|name| name.to_string_lossy().into_owned());
        let (Some(exe), Some(pkg)) = (requested, self.procs.get(&pid).and_then(|i| i.pkg.clone()))
        else {
            return;
        };
        self.send(Wire::Child {
            pkg,
            exe: exe.into_boxed_str(),
        });
    }

    fn build_pending(&mut self, pid: i32, regs: &libc::user_regs_struct) -> Pending {
        let nr = regs.orig_rax as i64;
        let mut pending = Pending {
            nr,
            ..Default::default()
        };

        match nr {
            bpf::SYS_OPEN => {
                if let Some(path) = self.resolve_at(pid, AT_FDCWD, regs.rdi) {
                    let kind = classify_open(regs.rsi as i32);
                    pending.obs.push((kind, path));
                }
            }
            bpf::SYS_OPENAT => {
                if let Some(path) = self.resolve_at(pid, regs.rdi as i32, regs.rsi) {
                    let kind = classify_open(regs.rdx as i32);
                    pending.obs.push((kind, path));
                }
            }
            bpf::SYS_OPENAT2 => {
                if let Some(path) = self.resolve_at(pid, regs.rdi as i32, regs.rsi) {
                    let how = read_u64(pid, regs.rdx);
                    let kind = match how {
                        Some(v) => classify_open((v as i32) & 0x1_ffff),
                        None => Kind::Probe,
                    };
                    pending.obs.push((kind, path));
                }
            }
            bpf::SYS_STAT | bpf::SYS_LSTAT | bpf::SYS_ACCESS => {
                if let Some(path) = self.resolve_at(pid, AT_FDCWD, regs.rdi) {
                    pending.obs.push((Kind::Probe, path));
                }
            }
            bpf::SYS_NEWFSTATAT | bpf::SYS_FACCESSAT | bpf::SYS_FACCESSAT2 => {
                let flags = if nr == bpf::SYS_NEWFSTATAT {
                    regs.r10 as i32
                } else {
                    0
                };
                if let Some(path) = self.resolve_at(pid, regs.rdi as i32, regs.rsi) {
                    pending.obs.push((Kind::Probe, path));
                } else if flags & libc::AT_EMPTY_PATH != 0 {
                    if let Some(path) = self.fd_path(pid, regs.rdi as i32) {
                        pending.obs.push((Kind::Probe, path));
                    }
                }
            }
            // `statx` takes dirfd, path, flags, mask. Modern glibc routes every
            // `stat` family call through it, so without this branch a current
            // distribution records no file metadata at all.
            bpf::SYS_STATX => {
                let flags = regs.rdx as i32;
                if let Some(path) = self.resolve_at(pid, regs.rdi as i32, regs.rsi) {
                    pending.obs.push((Kind::Probe, path));
                } else if flags & libc::AT_EMPTY_PATH != 0 {
                    if let Some(path) = self.fd_path(pid, regs.rdi as i32) {
                        pending.obs.push((Kind::Probe, path));
                    }
                }
            }
            bpf::SYS_READLINK => {
                if let Some(path) = self.resolve_at(pid, AT_FDCWD, regs.rdi) {
                    pending.obs.push((Kind::Readlink, path));
                }
            }
            bpf::SYS_READLINKAT => {
                if let Some(path) = self.resolve_at(pid, regs.rdi as i32, regs.rsi) {
                    pending.obs.push((Kind::Readlink, path));
                }
            }
            bpf::SYS_GETDENTS | bpf::SYS_GETDENTS64 => {
                if let Some(path) = self.fd_path(pid, regs.rdi as i32) {
                    pending.obs.push((Kind::Enumerate, path));
                }
            }
            bpf::SYS_CREAT | bpf::SYS_MKDIR | bpf::SYS_UNLINK | bpf::SYS_TRUNCATE => {
                if let Some(path) = self.resolve_at(pid, AT_FDCWD, regs.rdi) {
                    pending.obs.push((Kind::Write, path));
                }
            }
            bpf::SYS_MKDIRAT | bpf::SYS_UNLINKAT => {
                if let Some(path) = self.resolve_at(pid, regs.rdi as i32, regs.rsi) {
                    pending.obs.push((Kind::Write, path));
                }
            }
            bpf::SYS_RENAME | bpf::SYS_RENAMEAT | bpf::SYS_RENAMEAT2 => {
                let (old_dir, old_ptr, new_dir, new_ptr) = if nr == bpf::SYS_RENAME {
                    (AT_FDCWD, regs.rdi, AT_FDCWD, regs.rsi)
                } else {
                    (regs.rdi as i32, regs.rsi, regs.rdx as i32, regs.r10)
                };
                if let Some(path) = self.resolve_at(pid, old_dir, old_ptr) {
                    pending.obs.push((Kind::Write, path));
                }
                if let Some(path) = self.resolve_at(pid, new_dir, new_ptr) {
                    pending.obs.push((Kind::Write, path));
                }
            }
            bpf::SYS_CHDIR => {
                pending.cwd_change = true;
                if let Some(path) = self.resolve_at(pid, AT_FDCWD, regs.rdi) {
                    pending.obs.push((Kind::Chdir, path));
                }
            }
            bpf::SYS_FCHDIR => {
                pending.cwd_change = true;
            }
            bpf::SYS_EXECVE | bpf::SYS_EXECVEAT => {
                let (dirfd, ptr) = if nr == bpf::SYS_EXECVE {
                    (AT_FDCWD, regs.rdi)
                } else {
                    (regs.rdi as i32, regs.rsi)
                };
                if let Some(path) = self.resolve_at(pid, dirfd, ptr) {
                    pending.obs.push((Kind::Exec, path));
                }
            }
            _ => {}
        }
        pending
    }

    fn finish_pending(&mut self, pid: i32, pending: Pending, regs: &libc::user_regs_struct) {
        let ret = regs.rax as i64;
        let success = ret >= 0;
        let errno = (-ret) as i32;
        self.maybe_report(pid);

        // A build script's chdir changes the meaning of every later relative
        // path in this process.
        if pending.cwd_change && success {
            self.cwd_cache.remove(&pid);
        }

        if pending.obs.is_empty() {
            return;
        }

        let presence = match pending.nr {
            bpf::SYS_GETDENTS | bpf::SYS_GETDENTS64 => {
                if success {
                    Presence::Present
                } else {
                    Presence::Absent
                }
            }
            _ if success => Presence::Present,
            _ if errno == libc::ENOENT || errno == libc::ENOTDIR => Presence::Absent,
            // EACCES/ELOOP/EISDIR still prove something exists there.
            _ => Presence::Present,
        };

        let (pkg, manifest) = match self.procs.get(&pid) {
            Some(i) => (i.pkg.clone(), i.manifest.clone()),
            None => {
                self.stats.processes.fetch_add(1, Ordering::Relaxed);
                self.procs.insert(pid, Identity::anonymous());
                self.refresh_identity(pid);
                let i = self.procs.get(&pid);
                (
                    i.and_then(|i| i.pkg.clone()),
                    i.and_then(|i| i.manifest.clone()),
                )
            }
        };

        for (kind, path) in pending.obs {
            if kind == Kind::Exec {
                if let Some(key) = pkg.clone() {
                    if let Some(name) = path.file_name() {
                        self.send(Wire::Child {
                            pkg: key,
                            exe: name.to_string_lossy().into_owned().into_boxed_str(),
                        });
                    }
                }
                continue;
            }
            if kind == Kind::Chdir {
                continue;
            }
            // The shim appends to a log inside a directory named after this
            // process. That open is instrumentation, and its path would
            // otherwise carry a pid into the report.
            if is_instrumentation_path(self.scratch.as_deref(), &path) {
                continue;
            }
            let arc: Arc<Path> = Arc::from(path);
            match pkg.clone() {
                Some(key) => {
                    let _ = manifest;
                    self.send(Wire::Path {
                        pkg: Some(key),
                        kind,
                        path: arc,
                        presence,
                    });
                }
                None => {
                    self.send(Wire::Unattributed);
                }
            }
        }
    }

    /// Resolve a user pointer + dirfd into an absolute lexical path.
    fn resolve_at(&mut self, pid: i32, dirfd: i32, ptr: u64) -> Option<PathBuf> {
        let raw = read_cstr(pid, ptr)?;
        let path = PathBuf::from(OsString::from_vec(raw));
        if path.is_absolute() {
            return Some(crate::util::normalize(Path::new("/"), &path));
        }
        let base = if dirfd == AT_FDCWD {
            self.cwd_of(pid)?
        } else {
            self.fd_path(pid, dirfd)?
        };
        Some(crate::util::normalize(&base, &path))
    }

    fn cwd_of(&mut self, pid: i32) -> Option<PathBuf> {
        if let Some(p) = self.cwd_cache.get(&pid) {
            return Some(p.clone());
        }
        let p = std::fs::read_link(format!("/proc/{pid}/cwd")).ok()?;
        self.cwd_cache.insert(pid, p.clone());
        Some(p)
    }

    fn fd_path(&self, pid: i32, fd: i32) -> Option<PathBuf> {
        if fd < 0 {
            return None;
        }
        let raw = std::fs::read_link(format!("/proc/{pid}/fd/{fd}")).ok()?;
        let s = raw.to_string_lossy();
        let cleaned = s.strip_suffix(" (deleted)").unwrap_or(&s);
        Some(PathBuf::from(cleaned))
    }
}

fn classify_open(flags: i32) -> Kind {
    let acc = flags & libc::O_ACCMODE;
    if flags & libc::O_PATH != 0 {
        return Kind::Probe;
    }
    // A directory handle carries no content: `read(2)` on it fails with
    // `EISDIR` and the entries only arrive through `getdents64`, which is
    // recorded as `enumerate`. Opening the directory is an existence and
    // permission question, so it is a probe rather than a read.
    if flags & libc::O_DIRECTORY != 0 && acc == libc::O_RDONLY {
        return Kind::Probe;
    }
    if acc == libc::O_RDONLY && flags & libc::O_CREAT == 0 {
        Kind::Read
    } else {
        Kind::Write
    }
}

fn comm(pid: i32) -> String {
    std::fs::read_to_string(format!("/proc/{pid}/comm"))
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// Parse `/proc/<pid>/environ` into the handful of keys we are allowed to care
/// about. Values are used for attribution and then dropped; only names are
/// ever written to a report.
fn read_environ(pid: i32) -> HashMap<String, String> {
    const WANTED: &[&str] = &["CARGO_PKG_NAME", "CARGO_MANIFEST_DIR", "OUT_DIR"];
    let mut out = HashMap::new();
    let bytes = match std::fs::read(format!("/proc/{pid}/environ")) {
        Ok(b) => b,
        Err(_) => return out,
    };
    for entry in bytes.split(|b| *b == 0) {
        if entry.is_empty() {
            continue;
        }
        let Some(eq) = entry.iter().position(|b| *b == b'=') else {
            continue;
        };
        let key = String::from_utf8_lossy(&entry[..eq]);
        if !WANTED.contains(&key.as_ref()) {
            continue;
        }
        let value = String::from_utf8_lossy(&entry[eq + 1..]).into_owned();
        out.insert(key.into_owned(), value);
    }
    out
}

fn read_u64(pid: i32, addr: u64) -> Option<u64> {
    if addr == 0 {
        return None;
    }
    let mut buf = [0u8; 8];
    if read_mem(pid, addr, &mut buf) {
        Some(u64::from_ne_bytes(buf))
    } else {
        None
    }
}

fn read_mem(pid: i32, addr: u64, out: &mut [u8]) -> bool {
    if addr == 0 {
        return false;
    }
    let local = libc::iovec {
        iov_base: out.as_mut_ptr() as *mut libc::c_void,
        iov_len: out.len(),
    };
    let remote = libc::iovec {
        iov_base: addr as *mut libc::c_void,
        iov_len: out.len(),
    };
    let n = unsafe { libc::process_vm_readv(pid, &local, 1, &remote, 1, 0) };
    if n == out.len() as isize {
        return true;
    }
    if n < 0 {
        let errno = unsafe { *libc::__errno_location() };
        if errno == libc::ENOSYS {
            return peek_mem(pid, addr, out);
        }
    }
    false
}

/// Fallback for kernels without `process_vm_readv` (and for the rare short
/// read across an unmapped page boundary).
fn peek_mem(pid: i32, addr: u64, out: &mut [u8]) -> bool {
    let mut off = 0usize;
    while off < out.len() {
        let word_addr = addr + off as u64;
        let word = unsafe {
            libc::ptrace(
                libc::PTRACE_PEEKDATA,
                pid,
                word_addr as *mut libc::c_void,
                std::ptr::null_mut::<libc::c_void>(),
            )
        };
        if word == -1 && unsafe { *libc::__errno_location() } != 0 {
            return false;
        }
        let bytes = word.to_ne_bytes();
        let n = (out.len() - off).min(8);
        out[off..off + n].copy_from_slice(&bytes[..n]);
        off += n;
    }
    true
}

/// Read a NUL-terminated string from another process, capped at PATH_MAX.
fn read_cstr(pid: i32, addr: u64) -> Option<Vec<u8>> {
    if addr == 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut chunk = [0u8; 256];
    loop {
        let want = (MAX_PATH_BYTES - out.len()).min(chunk.len());
        if want == 0 {
            return None;
        }
        if !read_mem(pid, addr + out.len() as u64, &mut chunk[..want]) {
            return None;
        }
        match chunk[..want].iter().position(|b| *b == 0) {
            Some(p) => {
                out.extend_from_slice(&chunk[..p]);
                return if out.is_empty() { None } else { Some(out) };
            }
            None => out.extend_from_slice(&chunk[..want]),
        }
    }
}

fn getregs(pid: i32) -> Option<libc::user_regs_struct> {
    let mut regs = std::mem::MaybeUninit::<libc::user_regs_struct>::uninit();
    let rc = unsafe {
        libc::ptrace(
            libc::PTRACE_GETREGS,
            pid,
            std::ptr::null_mut::<libc::c_void>(),
            regs.as_mut_ptr() as *mut libc::c_void,
        )
    };
    if rc == -1 {
        None
    } else {
        Some(unsafe { regs.assume_init() })
    }
}

fn resume(pid: i32, op: libc::c_uint, sig: libc::c_int) {
    unsafe {
        libc::ptrace(
            op,
            pid,
            std::ptr::null_mut::<libc::c_void>(),
            sig as *mut libc::c_void,
        );
    }
}

fn prepare(cfg: &TraceConfig) -> io::Result<(Vec<bpf::SockFilter>, Vec<CString>, Vec<CString>)> {
    // execve(2) does not search PATH, and the child must not allocate or
    // consult the environment while it is a ptrace tracee. Resolve here.
    let program = resolve_program(&cfg.argv[0])
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "command not found"))?;
    let mut argv: Vec<CString> = Vec::with_capacity(cfg.argv.len());
    argv.push(
        CString::new(program.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in argv[0]"))?,
    );
    for a in cfg.argv.iter().skip(1) {
        argv.push(
            CString::new(a.as_bytes())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in argv"))?,
        );
    }

    let mut env: Vec<(OsString, OsString)> = std::env::vars_os().collect();

    // Append (do not replace) LD_PRELOAD so a build environment that already
    // uses a preload keeps working.
    if let Some(shim) = &cfg.shim {
        let mut preload = env
            .iter()
            .find(|(k, _)| k == "LD_PRELOAD")
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        let mut parts: Vec<OsString> = Vec::new();
        if !preload.is_empty() {
            parts.push(preload.clone());
        }
        parts.push(shim.as_os_str().to_os_string());
        preload = OsString::new();
        for (i, p) in parts.iter().enumerate() {
            if i > 0 {
                preload.push(":");
            }
            preload.push(p);
        }
        set_env(&mut env, "LD_PRELOAD", preload);
    }
    if let Some(log) = &cfg.env_log {
        set_env(&mut env, "OBVERSE_ENV_LOG", log.as_os_str().to_os_string());
    }

    let mut envp: Vec<CString> = Vec::with_capacity(env.len());
    for (k, v) in &env {
        let mut kv = k.clone();
        kv.push("=");
        kv.push(v);
        match CString::new(kv.as_bytes()) {
            Ok(c) => envp.push(c),
            Err(_) => continue,
        }
    }

    Ok((bpf::build_filter(), argv, envp))
}

/// Resolve `name` the way `execvp` would, but in the parent and without
/// relying on the child's environment.
fn resolve_program(name: &OsStr) -> Option<PathBuf> {
    let raw = name.as_bytes();
    if raw.contains(&b'/') {
        let p = PathBuf::from(name);
        return if is_executable(&p) {
            Some(std::path::absolute(p).ok()?)
        } else {
            None
        };
    }
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(p) {
        Ok(m) => {
            let mode = m.permissions().mode();
            m.is_file() && mode & 0o111 != 0
        }
        Err(_) => false,
    }
}

fn set_env(env: &mut Vec<(OsString, OsString)>, key: &str, value: OsString) {
    if let Some(slot) = env.iter_mut().find(|(k, _)| k == key) {
        slot.1 = value;
    } else {
        env.push((OsString::from(key), value));
    }
}

fn child_main(
    cfg: &TraceConfig,
    program: &[bpf::SockFilter],
    argv: &[CString],
    envp: &[CString],
    pipe_fds: [libc::c_int; 2],
) -> ! {
    unsafe {
        libc::close(pipe_fds[0]);

        // The parent must be the tracer before we do anything else.
        if libc::ptrace(
            libc::PTRACE_TRACEME,
            0,
            std::ptr::null_mut::<libc::c_void>(),
            std::ptr::null_mut::<libc::c_void>(),
        ) != 0
        {
            libc::_exit(126);
        }
        libc::kill(libc::getpid(), libc::SIGSTOP);

        let mut status: u8 = 1;
        if cfg.mode != TraceMode::Syscall
            && bpf::arch_supported()
            && bpf::install_filter(program) == 0
        {
            status = 0;
        }
        // Publish the seccomp result *before* stopping, so the parent can
        // read it as soon as the stop arrives.
        let bytes = [status];
        let _ = libc::write(
            pipe_fds[1],
            bytes.as_ptr() as *const libc::c_void,
            bytes.len(),
        );
        libc::kill(libc::getpid(), libc::SIGSTOP);

        let args: Vec<*const libc::c_char> = argv
            .iter()
            .map(|c| c.as_ptr())
            .chain(std::iter::once(std::ptr::null()))
            .collect();
        let envs: Vec<*const libc::c_char> = envp
            .iter()
            .map(|c| c.as_ptr())
            .chain(std::iter::once(std::ptr::null()))
            .collect();

        libc::execve(argv[0].as_ptr(), args.as_ptr(), envs.as_ptr());

        // exec failed: report and die without touching the shared allocator.
        let err = *libc::__errno_location();
        let msg = b"obverse: exec failed\n";
        let _ = libc::write(2, msg.as_ptr() as *const libc::c_void, msg.len());
        libc::_exit(if err == libc::ENOENT { 127 } else { 126 });
    }
}

pub struct EnvLog {
    pub banners: Vec<i32>,
    pub records: Vec<(i32, String, bool, bool)>,
}

/// Parse the shim's log into per-process banners and `(pid, name, present,
/// secure)` records.
pub fn parse_env_log(path: &Path) -> io::Result<EnvLog> {
    let text = std::fs::read(path)?;
    let mut log = EnvLog {
        banners: Vec::new(),
        records: Vec::new(),
    };
    for line in text.split(|b| *b == b'\n') {
        if line.is_empty() {
            continue;
        }
        if line[0] == b'#' {
            // `#obverse-shim	3	PID`
            if let Some(pid) = line
                .rsplit(|b| *b == b'\t')
                .next()
                .and_then(|p| std::str::from_utf8(p).ok())
                .and_then(|p| p.parse::<i32>().ok())
            {
                log.banners.push(pid);
            }
            continue;
        }
        let mut parts = line.split(|b| *b == b'\t');
        let Some(name) = parts.next() else { continue };
        let Some(state) = parts.next() else { continue };
        let pid = parts
            .next()
            .and_then(|p| std::str::from_utf8(p).ok())
            .and_then(|p| p.parse::<i32>().ok())
            .unwrap_or(0);
        let secure = state.contains(&b'S');
        let present = state.first() == Some(&b'P');
        let name = String::from_utf8_lossy(name).into_owned();
        if name.is_empty() || name.len() > 256 {
            continue;
        }
        log.records.push((pid, name, present, secure));
    }
    Ok(log)
}

/// Environment variable names that look like they carry credentials. The
/// value is never recorded either way; this classification only drives the
/// optional name-hashing mode and report annotations.
pub fn looks_sensitive(name: &str) -> bool {
    const NEEDLES: &[&str] = &[
        "SECRET",
        "TOKEN",
        "PASSWORD",
        "PASSWD",
        "APIKEY",
        "API_KEY",
        "CREDENTIAL",
        "PRIVATE",
        "SESSION",
        "AUTH",
        "COOKIE",
        "SIGNATURE",
    ];
    let upper = name.to_ascii_uppercase();
    NEEDLES.iter().any(|n| upper.contains(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scratch_dir_is_the_env_log_parent() {
        assert_eq!(
            scratch_dir(Some(Path::new("/cache/obverse/run-1841/env.log"))).as_deref(),
            Some(Path::new("/cache/obverse/run-1841"))
        );
        assert!(scratch_dir(None).is_none());
    }

    #[test]
    fn instrumentation_paths_are_not_observations() {
        let scratch = Path::new("/cache/obverse/run-1841");
        assert!(is_instrumentation_path(
            Some(scratch),
            Path::new("/cache/obverse/run-1841/env.log")
        ));
        assert!(is_instrumentation_path(Some(scratch), scratch));
        // A sibling directory whose name merely shares the prefix is a
        // different run and must still be reported.
        assert!(!is_instrumentation_path(
            Some(scratch),
            Path::new("/cache/obverse/run-18410/env.log")
        ));
        assert!(!is_instrumentation_path(
            Some(scratch),
            Path::new("/home/sifr/project/data/input.txt")
        ));
        assert!(!is_instrumentation_path(None, Path::new("/tmp/env.log")));
    }
}
