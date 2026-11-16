# Architecture

**English** | [العربية](ar/ARCHITECTURE.md)

Obverse answers one question with evidence instead of review: for every input
a Cargo build script actually consulted, does the script's declared cache
contract cover it, and does every declared rule correspond to a real input?

The important word is "actually". Reading `build.rs` shows intent. Cargo's
rebuild decision depends on what ran, so Obverse executes the real build under a
supervisor and reduces the result to a small, ordered, value-free vocabulary.

## Boundaries

In scope:

* Cargo build scripts and their descendants on Linux x86_64 with glibc.
* File system activity through the syscalls listed below.
* Environment lookups through `getenv`, `secure_getenv` and `__secure_getenv`.
* Reconciliation with `cargo::rerun-if-changed` and
  `cargo::rerun-if-env-changed`, including the legacy single-colon spelling.
* Isolated mutation experiments against a scratch copy of a package.

Out of scope and not claimed:

* Sandboxing, confinement, hermetic builds or security isolation.
* Proc-macro expansion, rustc dependency tracking for `include_str!` and
  `include_bytes!`, or incremental-compilation internals.
* Windows, macOS, musl or Linux on architectures other than x86_64.
* Acting as a cache. Obverse observes Cargo and does not replace it.

## Data flow

```
            +----------------------------------------------+
  obverse   | CLI (clap)                                   |
            |   trace . check . verify . shim . doctor     |
            +---------------+---------------+--------------+
                            |
              +-------------v-------------+        +------------------+
              | pipeline::run             |------->| report::assemble |
              |  spawn and supervise      |        | canonical JSON   |
              +-------+-----------+-------+        +------------------+
                      |           |
        +-------------v--+   +----v------------------+
        | trace::supervise|   | model::Aggregator     |
        |  ptrace loop    |-->|  bounded, deduped     |
        |  seccomp filter |   |  deterministic        |
        +-------+---------+   +-----------------------+
                |
                | Wire events over a bounded channel
   +------------v-------------+
   | traced process tree      |
   |  cargo -> build script -> cc
   |       -> rustc (ignored)
   |  LD_PRELOAD environment shim
   +--------------------------+
```

`pipeline::run` creates the environment log, materialises the shim, forks the
traced child, consumes events into an `Aggregator`, and assembles one
`TraceReport`. `check` and `verify` are separate commands with their own
reports.

## Supervisor startup

1. Resolve `argv[0]` against `PATH` in the parent, because `execve` does not
   search `PATH` and the child cannot safely allocate before the tracer is
   attached.
2. Build the environment for the child. An existing `LD_PRELOAD` is preserved
   and the shim is appended. `OBVERSE_ENV_LOG` names the per-run log file.
3. Fork. The child calls `PTRACE_TRACEME`, stops with `SIGSTOP`, installs the
   seccomp filter, publishes the filter result through a pipe, stops again, and
   calls `execve`.
4. The parent sets `PTRACE_O_TRACEFORK`, `TRACEVFORK`, `TRACECLONE`,
   `TRACEEXEC`, `TRACESECCOMP` and `EXITKILL`. If the kernel rejects
   `TRACESECCOMP`, the supervisor retries without it and switches to full
   syscall tracing.
5. If `--mode auto` was requested and the filter is unavailable, tracing
   continues in `syscall` mode and the report records it. If `--mode seccomp`
   was requested explicitly, failure is an error and no report is written.

The `LD_PRELOAD` shim is compiled by `build.rs`, embedded in the binary with
`include_bytes!`, and written at run time to a content-addressed path under the
cache directory. A missing C compiler leaves the tool usable and the
environment layer reported as unavailable.

## Traced syscalls

The seccomp filter returns `SECCOMP_RET_TRACE` only for the following calls.
Everything else is allowed without waking the tracer, which keeps a normal
Cargo build close to its untraced cost.

| Group | Syscalls |
| --- | --- |
| Open | `open`, `openat`, `openat2`, `creat` |
| Metadata | `stat`, `lstat`, `newfstatat`, `statx`, `access`, `faccessat`, `faccessat2` |
| Directories | `getdents`, `getdents64` |
| Links | `readlink`, `readlinkat` |
| Writes | `mkdir`, `mkdirat`, `unlink`, `unlinkat`, `rename`, `renameat`, `renameat2`, `truncate` |
| Working directory | `chdir`, `fchdir` |
| Execution | `execve`, `execveat` |

For each traced syscall, the supervisor reads registers at the seccomp stop,
builds a `Pending` record with the path arguments, resumes with exactly one
`PTRACE_SYSCALL` exit stop, and derives success, `ENOENT` or another error from
`rax`. In full syscall mode the same record is built at entry, recognised by
`rax == -ENOSYS`, and completed at exit.

The exec observation is completed at `PTRACE_EVENT_EXEC`. A successful
`execve` never returns, so an observation built at entry has no exit stop. A
failed `execve` produces no event and no child.

## Attribution

An observation belongs to a package only when the process is a Cargo build
script or descends from one. The executable check accepts `build-script-build`
and the `build_script_build-<hash>` form. Cargo sets `CARGO_PKG_NAME` and
`CARGO_MANIFEST_DIR` in the environment of both build scripts and `rustc`, so
environment-only attribution would smear rustc's file reads across packages.
It is not used.

The package key is `(CARGO_PKG_NAME, CARGO_MANIFEST_DIR)`. Two packages with the
same name in different directories remain separate. A process with no package
identity is counted as unattributed and never guessed into a package.

Identity is refreshed on `PTRACE_EVENT_EXEC` from `/proc/<pid>/environ`.
`OUT_DIR` is used to recognise self-generated files. Whether the environment
shim is mapped is reported after the first traced syscall of a build script,
because the dynamic loader has not run at the exec stop.

For a child executable, the report records the basename the process passed to
`execve`, not the inode `/proc/<pid>/exe` resolves to. The requested path is
what the build script ran, and it is stable across distributions.

## Path resolution

Every path is made absolute and normalised lexically. `.` and `..` are
resolved without consulting the file system. Symlinks are not resolved, so the
report names the path the process used.

Relative `openat`, `newfstatat`, `statx`, `readlinkat`, `faccessat` and similar
calls resolve their dirfd through `/proc/<pid>/fd/<n>`. A `" (deleted)"`
suffix is stripped. `AT_FDCWD` resolves through `/proc/<pid>/cwd`, cached per
process and invalidated by a successful `chdir` or `fchdir`.

`newfstatat(fd, "", ..., AT_EMPTY_PATH)` and the equivalent `statx` call
resolve the file descriptor itself.

## Kinds and presence

| Kind | Meaning |
| --- | --- |
| `read` | Opened for reading without `O_WRONLY`, `O_RDWR` or `O_CREAT`. |
| `probe` | Existence or permission question: `stat` family, `access`, `O_PATH`, or a directory opened read-only. |
| `enumerate` | `getdents` or `getdents64`: the directory entries are the input. |
| `readlink` | A symlink target was read. |
| `write` | Created, modified, renamed or removed. Kept as an output, not an input. |

Presence is one of `present`, `absent`, `mixed` or `unknown`. `ENOENT` and
`ENOTDIR` become `absent`. `EACCES`, `ELOOP` and `EISDIR` still prove that
something exists there and become `present`. A path that was both present and
absent during the run is `mixed`.

A directory opened read-only is a probe because a directory handle carries no
content. Only `getdents` or `getdents64` turns its entries into an input. An
`openat(dirfd, "x")` against that handle is a normal read of the file.

## Environment layer

`getenv` never enters the kernel, so ptrace cannot see it. The shim observes
three symbols:

* `getenv`
* `secure_getenv`
* `__secure_getenv`

For each lookup it writes the variable name, whether the value was present, and
whether the secure variant was used. It never reads, copies, hashes or writes a
value. It returns the real libc result unchanged and does not allocate on the
hot path. Each process that loads the shim writes a banner, so the supervisor
can distinguish "shim mapped but no lookup" from "shim not mapped".

Presence is deduplicated per thread with a fixed 64-entry cache. Names longer
than 63 bytes are logged on every lookup. The supervisor attributes log records
by pid, but only for pids that are already attributed to a package. Records
from other processes are dropped.

The layer sees libc calls and nothing else. A shell expands `$NAME` from its own
`environ` and never calls `getenv`, so that dependency is invisible. Direct
reads of `environ` are also invisible.

Coverage is reported at the trace level:

* `full`: every package with an observed build script mapped the shim.
* `partial`: some did and some did not.
* `unavailable`: none did, or the shim was disabled or could not be built.

When coverage is not `full` for a package, its declared environment rules are
`unknown`, never `excess`.

## Bounded state

Events cross a `sync_channel` whose capacity is `--queue-capacity` (default
65536, minimum 1). In the default mode a full queue drops the event, increments
`dropped`, and adds the `dropped-events` invalidation. `--strict-queue` blocks
instead and trades throughput for completeness.

The aggregator deduplicates paths into sorted vectors and caps:

* distinct paths per package: `--max-paths`, default 200000, with a floor of
  1024;
* environment names per package: 8192;
* child executables per package: 64.

Hitting a path cap records `distinct-path-cap`; hitting the environment cap
records `env-name-cap`. A report with any invalidation has `complete: false`.

## Canonical reports

`trace` writes pretty JSON with a trailing newline. The content has no pid,
timestamp, address, environment value or file content. Arrays are sorted by
path, kind and name. Object keys come from the serde structs and are stable.

The digest is computed over a semantic view: schema, tool version, host OS and
architecture, trace mode, environment coverage, completeness, invalidations and
package observations. Volatile counters, the command line, the shim mode and
the kernel release are excluded, so two runs of the same build produce the same
digest while the report still carries honest run statistics.

## Reconciliation (`check`)

`check` reads a saved build-script output file. It accepts the long-standing
`build/<pkg>-<hash>/output` layout and the current
`build/<pkg>/<hash>/run/stdout` layout. `--from-target-dir` discovers either
layout under a target directory or profile directory. `--output NAME=PATH`
attributes one file to one package; a path without a name is inferred from the
directory name.

For each observed input:

1. If it is under `OUT_DIR`, the target directory, the manifest's `target`, or
   looks like a build output under `target/.../build/.../out`, it is
   self-generated and suppressed.
2. If it is Obverse's own shim or run directory, or a system path (`/usr`,
   `/lib`, `/proc`, `/sys`, `/dev`, `/opt`, `/nix/store` and the other prefixes
   in `util::is_system_path`), it is suppressed and counted.
3. If it is in the Cargo registry, the rustup toolchain, or a rustlib
   directory, it is suppressed as external and counted.
4. If a declared path rule resolves to the path or to an ancestor directory,
   the input is covered.
5. `build.rs` and `Cargo.toml` are covered by Cargo itself.
6. Otherwise it is `missing`. A read, enumeration or readlink is an error. A
   probe is a warning, because a missing optional file can be deliberate.

For each declared rule:

* A path that does not exist at check time is `broken`. Cargo cannot watch it.
* A path that exists but was never observed is `excess`. It is an error only
  under `--strict`.
* An environment rule that was observed is covered.
* An environment rule that was not observed while the shim was active is
  `excess`.
* An environment rule that was not observed while the shim was inactive is
  `unknown`.

Observed environment names that Cargo already tracks itself (`CARGO_*`,
`OUT_DIR`, `TARGET`) are not reported as missing. Any other observed name
without a rule is `missing`, with a suggested `rerun-if-env-changed`
directive. Malformed directives are `broken` errors.

Findings are merged per `(kind, subject)` and sorted by severity, kind and
subject. A path that was both opened and stat'ed produces one line.

The global verdict is:

* `inconclusive` when the trace is incomplete or any rule is `unknown`;
* `needs_attention` when any finding has error severity;
* `empty` when no package was checked;
* `clean` otherwise. A package with only warning or info findings can still be
  part of a clean run.

Exit codes are 0 for clean, 1 for needs attention, 2 for usage or empty, and 3
for inconclusive.

## Mutation experiments (`verify`)

`verify` copies the package into a scratch directory, skipping `target` and
`.git`, and points `CARGO_TARGET_DIR` at a separate scratch target. It runs a
cold build, then a warm build. If the warm build reruns the build script, the
package is reported `nondeterministic`.

For each file input it mutates only the scratch copy, runs a build, reads the
saved stdout file, undoes the mutation, and runs another build to restore the
warm state. It records whether the script reran and whether the output bytes or
directives changed. "Reran" is decided by the saved stdout file's modification
time and length, because Cargo replays the `build-script-executed` message for
fresh builds.

Mutations are `content`, `touch`, `delete` or `create`. `auto` selects `content`
for an existing file and `create` for a missing one. A directory input mutates
its first regular file, or a synthetic child when the directory is empty.
Environment experiments set or unset one variable per run.

Verdicts are `reruns_and_changes_output`, `reruns_with_identical_output`,
`no_rerun` and `error`. A rule suggestion is emitted only when the verdict is
`reruns_and_changes_output`. Obverse never edits `build.rs`.

## Failure modes

| Situation | Report |
| --- | --- |
| seccomp refused in auto mode | `mode: syscall`, `requested_mode` records the request |
| seccomp required by `--mode seccomp` | error, no report |
| shim missing or compiler unavailable | `env_coverage: unavailable`, environment rules `unknown` |
| queue overflow | `dropped > 0`, `complete: false`, `dropped-events` |
| path or environment cap reached | the matching invalidation, `complete: false` |
| process with no attribution | counted, never guessed |
| tracee exits by signal | exit code `128 + signal` |
| cannot spawn the command | exit code 2 |
