# Design

Obverse exists to make one narrow question answerable with evidence instead of
review: **for every input a Cargo build script actually consulted, does the
script's declared cache contract cover it — and does every declared rule
correspond to a real input?**

The important word is *actually*. Reading `build.rs` tells you the intent;
Cargo's cache behaviour depends on what ran. Obverse therefore executes the
real build under a supervisor and reduces what it sees to a small, ordered,
value-free vocabulary.

## Product boundaries

In scope:

* Cargo build scripts and their descendants on Linux x86_64 glibc.
* File system access: open/openat/openat2, stat/lstat/newfstatat/access,
  getdents/getdents64, readlink/readlinkat, creat/mkdir/unlink/truncate/rename,
  chdir/fchdir, execve/execveat.
* Environment *name* lookups through `getenv`, `secure_getenv` and
  `__secure_getenv`.
* Reconciliation with `cargo::rerun-if-changed` and
  `cargo::rerun-if-env-changed` (both `cargo::` and legacy `cargo:` spelling).
* Isolated mutation experiments against a scratch copy.

Explicitly out of scope, and not claimed:

* Sandboxing, confinement, hermetic builds or security isolation.
* Proc-macro expansion, rustc's `include_str!`/`include_bytes!` dependency
  tracking, or incremental-compilation internals.
* Windows, macOS, musl or non-x86_64 Linux.
* Being a cache. Obverse observes Cargo; it does not replace it.
* Reproducing upstream bugs. Local regressions model shapes of failures; see
  [REGRESSIONS.md](REGRESSIONS.md).

## Architecture

```
            ┌──────────────────────────────────────────────┐
  obverse   │ CLI (clap)                                   │
            │   trace · check · verify · shim · doctor     │
            └───────────────┬──────────────────────────────┘
                            │
              ┌─────────────▼─────────────┐        ┌──────────────────┐
              │ pipeline::run             │───────▶│ report::assemble │
              │  spawn + supervise        │        │ canonical JSON   │
              └───────┬───────────┬───────┘        └──────────────────┘
                      │           │
        ┌─────────────▼──┐   ┌────▼──────────────────┐
        │ trace::supervise│   │ model::Aggregator     │
        │  ptrace loop    │──▶│  bounded, deduped     │
        │  seccomp filter │   │  deterministic        │
        └───────┬─────────┘   └───────────────────────┘
                │ Wire events (bounded mpsc)
   ┌────────────▼─────────────┐
   │ traced process tree       │
   │  cargo ─ build-script ─ cc│
   │      └─ rustc (ignored)   │
   │  LD_PRELOAD env shim      │──▶ names-only log
   └───────────────────────────┘
```

### Why seccomp + ptrace

`PTRACE_SYSCALL` stops twice per syscall. A `cargo build` makes millions of
syscalls, so tracing all of them turns a two-second build into a minute and
distorts the very cache behaviour being measured. Instead the child installs a
BPF program that returns `SECCOMP_RET_TRACE` only for the syscalls in
`trace/bpf.rs::TRACED_SYSCALLS`; everything else is allowed with no tracer
wake-up. The filter is inherited by descendants across fork and exec.

If the filter cannot be installed, the supervisor falls back to full syscall
tracing and records `mode: syscall` in the report. If `--mode seccomp` was
requested explicitly, failure is an error rather than a silent downgrade.

For a traced syscall, the supervisor reads registers at the seccomp stop,
records the path arguments, resumes with `PTRACE_SYSCALL` for exactly one exit
stop, and uses `rax` to derive success/`ENOENT`/other. In full-syscall mode the
same `Pending` record is built at entry (recognised by `rax == -ENOSYS`) and
completed at exit.

### Attribution

The model needs to answer "which package caused this observation?" without
smearing. Cargo sets `CARGO_PKG_NAME`, `CARGO_MANIFEST_DIR` and `OUT_DIR` in
the environment of both build scripts and rustc. Environment-only attribution
is therefore wrong: rustc opens the package's source files too.

Obverse attributes a process if and only if:

* its executable is a build script (`build-script-build`, including the
  `build_script_build-<hash>` form), or
* it descends from such a process (fork/vfork/clone inheritance in the ptrace
  event loop).

The package key is `(CARGO_PKG_NAME, CARGO_MANIFEST_DIR)`, so two packages with
the same name in different directories stay separate. A process with no
attribution is counted as unattributed, never guessed into a package. The
`parallel` workspace fixture asserts zero cross-package observations, and the
`one_fails` workspace asserts a failing sibling does not poison the other.

On `PTRACE_EVENT_EXEC` the identity is refreshed from `/proc/<pid>/environ`
because an exec can change environment and executable. The build-script
identity is only reported after the first traced syscall completes, because at
the exec stop the dynamic loader has not run yet: any shim-mapping check there
would be a false negative.

The child executable is recorded at that same event, from the path the process
passed to `execve`, not from `/proc/<pid>/exe`. The requested path is what the
build script ran (`/usr/bin/sh`), while `/proc/<pid>/exe` may name the inode it
resolves to (`bash`), which differs between distributions. The exec event is
the only reliable place to complete this observation: a successful `execve`
never returns, so no syscall exit stop follows, and an observation built at the
entry stop would be discarded. A failed `execve` produces no event, so a child
is only reported when it actually ran.

### Dirfds and relative paths

A build script that opens a directory and calls `openat(dirfd, "x")` names a
file relative to the directory, not the cwd. Obverse resolves the dirfd through
`/proc/<pid>/fd/<n>`, strips a ` (deleted)` suffix, and lexically joins the
path. `AT_FDCWD` resolves through `/proc/<pid>/cwd`, cached per process and
invalidated by a successful `chdir`/`fchdir`. Paths are normalised lexically
(`.`/`..`) without resolving symlinks, so the report shows the path the process
used.

`fstatat(fd, "", ..., AT_EMPTY_PATH)` resolves the fd itself.

### Missing paths, directories, symlinks

* `ENOENT`/`ENOTDIR` → `presence: absent`. This is a first-class observation:
  a probe of a path that does not exist is exactly how "the file appeared
  later" bugs are born.
* Other errors (`EACCES`, `ELOOP`, `EISDIR`) → `present`: something exists
  there.
* `getdents64` is a dependency on the directory itself, so the report records
  the directory as `enumerate`, not its entries.
* `open(O_RDONLY|O_DIRECTORY)` is a `probe`: a directory handle yields no
  content (`read(2)` on it fails), so only `getdents64` turns its entries into
  an input. An `openat(dirfd, "x")` against that handle is a normal `read` of
  the file.
* `readlink` is recorded as `readlink` on the link path; a subsequent open of
  the link is a separate `read` observation.

### Environment layer

`getenv` never reaches the kernel, so ptrace cannot see it. A small C shared
object (`shim/envshim.c`) is compiled by `build.rs` and embedded in the binary
with `include_bytes!`; it is materialised into a content-addressed cache path at
run time and injected by appending to `LD_PRELOAD` (never replacing an existing
value).

The shim:

* observes only `getenv`, `secure_getenv` and `__secure_getenv`;
* records `NAME`, presence (`P`/`A`), secure flag and pid to an append-only
  log owned by the supervisor;
* never reads, copies, hashes or writes a value;
* returns the real libc result unchanged and never allocates on the hot path;
* writes a per-process banner so the supervisor can distinguish "shim mapped
  but never called `getenv`" from "shim not mapped".

Presence is deduplicated per process/thread with a small fixed cache, so a
lookup loop does not produce unbounded log growth. The supervisor attributes
log records by pid, but only ppids that are build-script processes; pids that
are not attributed are dropped, not guessed.

The layer sees libc calls and nothing else. A shell expands `$NAME` from its
own copy of `environ` and never calls `getenv`, so a variable a shell expands
in place is not an observation: a build script that depends on the environment
through a shell is outside what this layer can see use of, even though the
variable reaches the child. A name is recorded when a process, in the build
script's tree, asks libc for it.

Coverage is reported as `full`, `partial` or `unavailable`. If the layer is not
active for a package, declared env rules become `unknown`; they are never
called excess on the strength of missing evidence.

### Bounded memory

The supervisor→aggregator channel is a `sync_channel` with a configurable
capacity. In the default mode a full queue drops the event, increments
`dropped`, and the report is marked incomplete with a `dropped-events`
invalidation. `--strict-queue` blocks instead, trading throughput for
completeness. The aggregator deduplicates paths into sorted vectors and caps
distinct paths per package (`--max-paths`, default 200 000), recording
`distinct-path-cap` if the cap is hit. Nothing grows with event count.

### Canonical reports

`report.rs` builds a structure with no pids, timestamps, addresses, environment
values or file contents. Arrays are sorted by path/kind/name; object keys are
serde-derived and stable. The digest is computed over a semantic view that
excludes volatile counters and the kernel string, so two runs of the same build
produce the same digest while still letting the report carry honest run
statistics. `to_canonical_json` emits pretty JSON with a trailing newline.

### Reconciliation (`check`)

For each observed input:

1. if it lies in `OUT_DIR` / the target directory / the manifest's `target`,
   it is self-generated and suppressed (counted);
2. if it is `/usr`, `/lib`, `/proc`, the registry, the rustlib, or Obverse's
   own shim/scratch, it is suppressed (counted);
3. if a declared path rule resolves to the path or is an ancestor directory,
   it is covered;
4. `build.rs` and `Cargo.toml` are covered by Cargo itself;
5. otherwise it is `missing`, with a severity that depends on kind: a read,
   enumeration or readlink is an error; a probe is a warning (it may be a
   deliberate optional dependency).

For each declared rule:

* path rule that does not exist at check time → `broken` (Cargo cannot watch
  it; this is the Floresta #1519 shape);
* path rule that exists but was never observed → `excess` (`error` only under
  `--strict`);
* env rule that was observed → covered;
* env rule not observed while the shim was active → `excess`;
* env rule not observed while the shim was inactive → `unknown`.

Observed env names that Cargo already tracks itself (`CARGO_*`, `OUT_DIR`,
`TARGET`) are not reported as missing; anything else is `missing` with a
suggested `rerun-if-env-changed`.

Findings are merged per `(kind, subject)`, sorted by severity/kind/subject, so
a path opened and stat'ed produces one line.

### Mutation experiments (`verify`)

`verify` copies the package (skipping `target` and `.git`) into a scratch
directory and sets `CARGO_TARGET_DIR` there. It performs a cold build and a
warm build to establish a baseline; if the warm build reruns the script, the
package is reported `nondeterministic`.

For each mutation it mutates only the scratch copy, runs a build, reads the
saved stdout file, undoes the mutation, and runs another build to restore the
warm state. "Did the script rerun" is decided by the saved stdout file's
mtime+length, because Cargo replays `build-script-executed` messages for fresh
builds too. The verdict combines `reran` and `output_changed`, and suggestions
are emitted only for mutations that both rerun and change output. Nothing in
the caller's tree is modified.

## Failure modes and honesty

| Situation | Report |
| --- | --- |
| seccomp refused | `mode: syscall`, `requested_mode` records what was asked |
| seccomp explicitly required | hard error, no report |
| shim missing/compiler unavailable | `env_coverage: unavailable`; env rules `unknown` |
| queue overflow | `dropped > 0`, `complete: false`, `dropped-events` |
| path cap reached | `distinct-path-cap` invalidation, `complete: false` |
| process with no attribution | counted in `unattributed_events`, never guessed |
| tracee exits by signal | exit code `128 + signal` |

The invalidation list is sorted and deduplicated, so an incomplete report still
has a deterministic digest.

## Testing strategy

* Unit tests for the model, directive parser, seccomp program shape, check
  logic and mutation selection.
* A live fixture suite (`tests/fixtures.rs`) that runs the real binary over
  real `cargo build --offline` for 40+ packages and workspaces, including
  nested children, parallel packages, relative dirfds, symlinks,
  missing/created files, directory enumeration, env present/absent/error exits,
  Unicode paths and large reads.
* Contrast tests for the two shapes of under-declaration that produced real
  public bugs (see REGRESSIONS.md).
* A 100-changing / 100-neutral mutation matrix (`scripts/mutation-matrix.py`).
* Determinism (same report bytes/digest twice), privacy (the secret value never
  appears in any report), and bounded-queue (capacity 1 forces invalidation)
  tests.
* Hosted CI on Ubuntu runs build, clippy, format check, unit + fixture tests
  and the mutation matrix.

Measurements, counts and the exact test list are kept in
[MEASUREMENTS.md](MEASUREMENTS.md).
