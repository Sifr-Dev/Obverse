# Limits

**English** | [العربية](ar/LIMITS.md)

Obverse is an observation and reconciliation tool. It is not a sandbox, a cache,
a hermeticity checker or a proof that a build is reproducible.

## Platform

* Linux x86_64 with glibc only. The seccomp filter and the syscall numbers are
  x86_64-specific.
* The supervisor needs ptrace. Yama `ptrace_scope` must be 0 or 1. Containers
  that block `PTRACE_TRACEME` or `PTRACE_SETOPTIONS` cannot run `trace`.
* The environment shim is an `LD_PRELOAD` shared object built with `cc`. Without
  a C compiler the tool still builds, but environment coverage is
  `unavailable`.
* Static or statically linked build scripts, non-glibc libcs, a stripped or
  ignored `LD_PRELOAD`, and setuid binaries prevent the shim from loading. The
  report says so and environment rules become `unknown`.

## What the syscall layer does not see

* Operations that never reach the traced syscalls. File content read through
  `io_uring`, `sendfile`, `splice` or a direct `mmap` after an open is
  attributed to the open, not to the transfer.
* `open_by_handle_at`, `name_to_handle_at`, `fanotify` and other metadata
  interfaces outside the table in `ARCHITECTURE.md`.
* Reads performed by a process that is not a build script and does not descend
  from one. `rustc`, proc macros and Cargo itself are not attributed.
* Files reached only through an already open file descriptor before Obverse
  could observe the open.
* Hard links and bind mounts are reported as the path the process used. Two
  paths to one inode are two observations, not one canonical object.
* Paths are normalised lexically. Symlinks are not resolved, so the report
  names the link path for a `readlink` and the opened path for a later read.

## What the environment layer does not see

* Values. Only names, presence and the secure flag are recorded. A value never
  enters the log, report or digest.
* Shell expansion. A shell that expands `$NAME` from its own environment does
  not call `getenv`, so the dependency is not recorded.
* Direct access to `environ`, `getenv` implementations other than glibc's, and
  lookups in static binaries.
* Lookups by processes outside the build script's attribution tree.
* Environment coverage is reported per package name. If one run contains two
  packages with the same name in different manifests, path attribution stays
  separate but one package's environment rules can remain `unknown`.

## Bounded instrumentation

* Events are dropped when the bounded queue fills. The report is marked
  incomplete and `check` returns `inconclusive` for verdicts that depend on
  missing events.
* `--max-paths` caps distinct paths per package at 200000 by default. Lower
  values are raised to 1024.
* Environment names are capped at 8192 per package and child executables at 64
  per package. A cap produces an invalidation, not unbounded memory.
* The environment shim deduplicates presence per thread with a 64-entry cache.
  Names longer than 63 bytes are written on every lookup. A very large number
  of distinct lookups therefore produces a larger log, although the reported
  set remains deduplicated.
* Full syscall tracing, used when seccomp is unavailable, stops twice per
  syscall and can slow a build by an order of magnitude. That changes timing,
  not the set of observed inputs, but it can expose or hide timing-sensitive
  behaviour in a build script.

## Reconciliation limits

* `check` needs a saved build-script output file. Cargo does not save output
  for a build script that exits non-zero, so a failing script with no saved
  output has no rule set to reconcile. `--build-failed` analyses an error-path
  build where Cargo did save the output, for example a script that succeeds and
  leaves the crate to fail compilation.
* Rule paths are resolved relative to the package manifest directory, matching
  Cargo. A rule outside the package is judged by the path it names, not by what
  the author intended.
* Self-generated files are recognised by location (`OUT_DIR`, the target
  directory, paths containing `/target/` and `/build/` and `/out/`). A genuine
  input stored in such a location is suppressed.
* System paths are suppressed by prefix. A project checked out under `/opt` or
  `/nix/store` can therefore have its own source files suppressed.
* A missing declared path is a warning, not an error. Cargo will treat it as
  changed on every build, but the check verdict stays clean unless another
  finding is an error.
* An `excess` rule is informational unless `--strict` is used. A rule can be
  legitimate for a different platform or feature configuration that this run
  did not exercise.

## Mutation limits

* `verify` needs a package that builds with `cargo build --offline`. It copies
  the source tree but not `target`, and it does not fetch dependencies.
* The scratch copy preserves symlinks and regular files. It does not preserve
  ownership, extended attributes, ACLs or hard-link identity.
* A directory mutation changes the first regular file in the directory, or
  creates a synthetic child when the directory is empty. It does not exercise
  every entry.
* "Reran" depends on Cargo's saved stdout timestamp and length. A build script
  that rewrites identical output still counts as having run, which is correct
  for the cache question.
* The mutation report is advisory. Obverse never edits `build.rs` and never
  applies a suggested directive.

## Evasion and security

A build script can deliberately evade observation. Examples include raw system
calls that bypass libc, a different syscall ABI, ptrace detection, closing the
environment log, or reading a file through a mechanism not in the traced set.
Obverse is a development aid. It is not a security boundary and must not be
used to confine untrusted code.

## Report contents

* The trace report records the command line. Arguments can contain secrets,
  paths and credentials. Review a report before sharing it.
* Paths and environment variable names are recorded because they are the
  subject of the analysis. Values, file contents, process ids, timestamps and
  memory addresses are not.
* The host kernel release is recorded in the report but excluded from the
  digest, so it does not change a comparison between two builds on different
  kernels.
