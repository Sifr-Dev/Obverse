<p align="center"><img src="assets/brand/product.svg" alt="Obverse" width="64" height="64"></p>

# Obverse

<p>
  <img alt="Rust" src="https://img.shields.io/badge/RUST-2021-ce422b?style=flat-square">
  <img alt="Linux only" src="https://img.shields.io/badge/PLATFORM-linux-fcc624?style=flat-square">
  <img alt="License MIT" src="https://img.shields.io/badge/LICENSE-MIT-green?style=flat-square">
  <a href="https://github.com/Sifr-Dev/Obverse/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/Sifr-Dev/Obverse/actions/workflows/ci.yml/badge.svg"></a>
</p>

<p align="center"><a href="README.ar.md">العربية</a> · <strong>English</strong></p>

Obverse is a Linux-first verifier for the cache contract between a Cargo build
script and Cargo's rebuild decision. It observes what a build script actually
read, reconciles that with the `rerun-if-changed` and `rerun-if-env-changed`
directives the script declared, and reports the difference.

It answers two questions for every Cargo package in a build:

1. **Under-declaration.** Did the build script read a file or environment
   variable that its directives do not cover? Cargo will reuse a stale result
   after that input changes.
2. **Over-declaration.** Did the script declare a rule that has no observed
   input, or a path that does not exist? Cargo will rerun the script when
   nothing relevant changed.

Obverse is for the person who owns the build script and wants evidence rather
than a review checklist. It runs the real command, records what the build
scripts consulted, and produces canonical JSON that can be compared between
runs.

Obverse is not a cache, a sandbox, an SBOM generator, a syscall browser, or a
hermeticity claim. It runs your command as your user, with your permissions, and
observes it.

## Status

Linux x86_64 with glibc. The tracer installs a seccomp-BPF filter and uses
ptrace (`PTRACE_EVENT_SECCOMP`) to stop only on file, directory, exec and cwd
syscalls, falling back to full syscall tracing when seccomp is unavailable. The
environment layer is an `LD_PRELOAD` shim that records names only.

There are no Windows, macOS, musl, sandboxing, hermeticity or proc-macro claims.
A build script can still do anything a normal build script can do.

## Install

```bash
cargo build --release
./target/release/obverse doctor
```

A C compiler (`cc`) is needed at build time to compile the `LD_PRELOAD` shim.
Without one the tool still builds, and environment coverage is reported as
`unavailable` rather than guessed.

## Quick start

This runs the bundled `read_one` fixture, which declares the file it reads.

```bash
./target/release/obverse doctor

cd fixtures/cases/read_one
export CARGO_TARGET_DIR=/tmp/obverse-quickstart-target
../../../target/release/obverse trace --out /tmp/obverse-quickstart.json -- cargo build --offline
../../../target/release/obverse check --report /tmp/obverse-quickstart.json --from-target-dir "$CARGO_TARGET_DIR"
```

```text
obverse doctor
  version: 0.1.0
  host: linux x86_64 (glibc, kernel 7.3.6-zen1-1-zen)
  yama ptrace_scope: 1 (0 or 1 required for the supervisor)
  seccomp actions: kill_process kill_thread trap errno user_notif trace log allow
  env shim: ~/.cache/obverse/shim/libobverse_envshim-ba4fb7c63ae60a90.so
  cgroup memory limit: unavailable
   Compiling read-one v0.1.0 ($HOME/repos/Obverse/fixtures/cases/read_one)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.22s
obverse: traced `cargo build --offline` (mode seccomp, env full, 3053 events, 61 processes, 1 packages)
  read-one                        23 inputs (9 probes),   0 env names, children: [-]
  report: /tmp/obverse-quickstart.json
  digest: 9452a84010c5e0a09a10f0c3c86016d8be7d549830b2a850b4d52687e5a121d6
obverse check: 1 package(s), 0 missing, 0 excess, 0 broken, 0 unknown
  suppressed: 14 system paths, 0 toolchain/registry paths, 7 self-generated paths (not reported as missing rules)

  read-one [clean]  23 inputs, 2 covered, 1 rules

  verdict: clean (digest d6d3ef314514dfee)
```

The trace report is canonical JSON. The check report names every observed input,
every declared rule, every finding and a digest. A worked example that starts
with an undeclared read and ends with a clean check is in
[docs/VERIFICATION.md](docs/VERIFICATION.md).

## Commands

### `obverse trace`

```bash
obverse trace --out report.json -- cargo build --offline
```

Runs the command under the supervisor and writes canonical JSON that contains no
environment values or file contents. The report contains, per Cargo package
(attributed by `CARGO_PKG_NAME` and `CARGO_MANIFEST_DIR`):

* path observations as `(kind, path, presence, hits)`, where kind is `read`,
  `probe`, `enumerate`, `readlink` or `write`;
* environment observations as `(name, presence, secure, hits)`, with no values;
* child executable basenames;
* whether the environment shim was mapped into that package's build scripts.

Exit status is the traced command's exit status, clamped to 0 through 255, so
`obverse trace -- cargo build` fails exactly when `cargo build` fails. A report
that cannot be written is a usage error with exit code 2.

Useful flags: `--mode auto|seccomp|syscall`, `--no-shim`, `--queue-capacity N`,
`--strict-queue`, `--max-paths N`, `--quiet`.

### `obverse check`

```bash
obverse check --report report.json --from-target-dir target
obverse check --report report.json --output demo=target/debug/build/demo-<hash>/output
```

Reconciles observations with the saved build-script output (`output` or
`run/stdout`). Findings are:

* `missing`: an observed input with no covering rule;
* `excess`: a declared rule with no observed input;
* `broken`: a declared path that is missing, or a malformed directive;
* `unknown`: a rule that cannot be decided because coverage is incomplete.

System paths, toolchain and registry paths, and self-generated `OUT_DIR` files
are suppressed and counted, never reported as missing rules.

`--build-failed` analyses an error-path build. `--strict` promotes
"declared but never observed" to an error. `--package NAME` restricts the
analysis. `--json-out PATH` writes the check report.

Exit codes: 0 clean, 1 needs attention, 2 usage or empty, 3 inconclusive.

### `obverse verify`

```bash
obverse verify --package fixtures/cases/read_one \
  --input data/input.txt --json-out verify.json
```

Copies the package into a scratch directory with its own `CARGO_TARGET_DIR`,
builds cold and warm, then mutates one input at a time. It records whether the
script ran again and whether the saved output bytes or directives changed.
Every mutation is undone and the warm state is re-established between
experiments. The caller's source tree and target directory are never written
to, and Obverse never edits `build.rs`.

Inputs can be files or directories. Mutations are `auto`, `content`, `touch`,
`delete` or `create`. Environment experiments use `--env NAME=VALUE` or
`--env unset:NAME`. The package must build with `cargo build --offline`.

Exit codes: 0 no errors, 1 at least one mutation errored, 2 usage or a failed
baseline build.

### `obverse doctor`

Prints host and kernel, Yama `ptrace_scope`, available seccomp actions, the
materialised shim path and the cgroup memory limit. It is the first command to
run when tracing does not start.

## What it observes

* **Attribution is process identity, not environment guessing.** A process is
  attributed to a package only if it is a `build-script-build` binary or has
  been executed by one. `rustc` also carries `CARGO_PKG_NAME`, so attributing on
  the environment alone would smear rustc's reads across packages.
* **Dirfds are resolved through `/proc/<pid>/fd/<n>`.** Relative `openat` and
  `fstatat` calls against a directory fd are resolved to the file they name,
  not to the cwd.
* **Missing paths are observations.** A probe or open that returns `ENOENT` is
  recorded with `presence: absent`, because a file appearing later can change
  the output.
* **Directory enumeration is a dependency on the directory**, not on each entry.
* **Environment is names only.** The shim observes `getenv`, `secure_getenv`
  and `__secure_getenv` and logs the name, presence and secure flag. Values
  never enter the log, report or digest.
* **Bounded by construction.** Events cross a bounded channel. Overflow drops
  events, increments a counter and marks the report `complete: false` with an
  explicit `dropped-events` invalidation. Per-package path and environment caps
  likewise produce an invalidation instead of unbounded growth.
* **Deterministic.** The report contains no pid, timestamp, address or file
  content. Arrays are sorted by content, so the same build serialises to the
  same bytes and digest on the same platform.

## Limits

Obverse is a development aid, not a security boundary.

* Linux x86_64 glibc only. The syscall table and seccomp architecture check are
  x86_64-specific.
* Static or statically linked build scripts, non-glibc libcs, `LD_PRELOAD`
  stripping and setuid binaries make environment coverage unavailable. Rules
  are then `unknown`, not "excess".
* A file read through `io_uring`, `sendfile` or `splice` is attributed to its
  open, not to the transfer.
* A build script can deliberately evade observation with raw system calls,
  ptrace detection, or by closing the environment log.
* Paths are reported as the process used them. Hard links and bind mounts are
  not canonicalised to one inode.
* `verify` needs an offline-buildable package. It copies source but not
  `target`, and it does not fetch dependencies.
* The trace report records the command line, which can contain sensitive
  arguments.

The full boundary is in [docs/LIMITS.md](docs/LIMITS.md).

## Documentation

* [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): observation model, attribution,
  reconciliation and report format.
* [docs/VERIFICATION.md](docs/VERIFICATION.md): test layers, regression models,
  the mutation matrix and a worked end-to-end example.
* [docs/LIMITS.md](docs/LIMITS.md): platform, coverage and semantic limits.
* [docs/ar/](docs/ar/): Arabic editions of the three documents, one page per
  English page.

<p align="center"><picture><source media="(prefers-color-scheme: light)" srcset="assets/brand/lockup-horizontal-light.svg"><img src="assets/brand/lockup-horizontal-dark.svg" alt="Sifr" width="240"></picture><br><sub><a href="https://sifr.is-a.dev/p/obverse/">Obverse</a> · part of <a href="https://sifr.is-a.dev">Sifr</a> · <a href="assets/brand/README.md">Brand assets</a></sub></p>

## License

MIT, see [LICENSE](LICENSE). Copyright (c) 2026 Mohamed Salahy.

