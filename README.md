# Obverse

<p>
  <img alt="Rust" src="https://img.shields.io/badge/RUST-2021-ce422b?style=flat-square">
  <img alt="Linux only" src="https://img.shields.io/badge/PLATFORM-linux-fcc624?style=flat-square">
  <img alt="License MIT" src="https://img.shields.io/badge/LICENSE-MIT-green?style=flat-square">
  <a href="https://github.com/Sifr-Dev/Obverse/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/Sifr-Dev/Obverse/actions/workflows/ci.yml/badge.svg"></a>
</p>

**Provisional name.** Obverse is a Linux-first verifier for the cache contract
between a Cargo build script and Cargo's rebuild decision. It observes what a
build script *actually* consulted, reconciles that with the
`cargo::rerun-if-changed` / `cargo::rerun-if-env-changed` directives the script
declared, and then mutates inputs in an isolated copy to show which ones really
change the generated output.

It answers two questions:

1. **Under-declaration:** did the build script read a file or environment
   variable that its `rerun-if-*` directives do not cover? (A stale build.)
2. **Over-declaration:** did it declare a rule that no observation justifies, or
   a path that does not exist? (A build that reruns forever.)

Obverse is *not* a cache, a sandbox, an SBOM generator, a syscall browser, or a
hermeticity claim. It runs your command as your user, with your permissions, and
observes it. See [Limits](#limits).

## Status

Linux x86_64, glibc. The tracer installs a seccomp-BPF filter and uses ptrace
(`PTRACE_EVENT_SECCOMP`) to stop only on file, directory, exec and cwd
syscalls, falling back to full syscall tracing when seccomp is unavailable. The
environment layer is an `LD_PRELOAD` shim that records **names only**.

There are no Windows, macOS, musl, sandboxing, hermeticity or proc-macro
claims. Build scripts are observed as ordinary untraced-except-for-syscalls
processes; a build script can still do anything a normal build script can do.

The name "Obverse" is provisional and carries a documented medium
search/trademark-adjacency risk; see [docs/NAME.md](docs/NAME.md).

## Install

```bash
cargo install --path .          # or: cargo build --release
obverse doctor
```

A C compiler (`cc`) is needed at build time to compile the LD_PRELOAD shim.
Without one the tool still builds, and env coverage is reported as
`unavailable` rather than guessed.

## Commands

### `obverse trace`

```bash
obverse trace --out report.json -- cargo build --offline
```

Runs the command under the supervisor and writes canonical, secret-free JSON.
The report contains, per Cargo package (attributed by `CARGO_PKG_NAME` +
`CARGO_MANIFEST_DIR`):

* path observations as `(kind, path, presence, hits)`, where kind is
  `read`, `probe`, `enumerate`, `readlink` or `write`;
* environment observations as `(name, presence, secure, hits)` — **no values**;
* child executable basenames;
* whether the environment shim was actually mapped into that package's build
  script(s).

Exit status is the traced command's exit status (clamped to 0–255), so
`obverse trace -- cargo build` fails exactly when `cargo build` fails.

Useful flags: `--mode auto|seccomp|syscall`, `--no-shim`,
`--queue-capacity N`, `--strict-queue`, `--max-paths N`, `--quiet`.

### `obverse check`

```bash
obverse check --report report.json --from-target-dir target
# or: --output demo=target/debug/build/demo-<hash>/output
```

Reconciles the observations with the saved build-script output (`output` or
`run/stdout`). Findings are `missing` (observed input with no rule), `excess`
(rule with no observation), `broken` (declared path missing, malformed
directive) and `unknown` (cannot be decided because coverage is incomplete).
System paths, toolchain/registry paths and self-generated `OUT_DIR` files are
suppressed and counted, never reported as missing rules.

`--build-failed` analyses an error-path build; `--strict` promotes "declared but
never observed" to errors.

Exit codes for `check`: `0` clean, `1` needs attention, `2` usage/empty,
`3` inconclusive (incomplete trace or `unknown` rules).

### `obverse verify`

```bash
obverse verify --package fixtures/cases/read_one \
  --input data/input.txt --json-out verify.json
```

Copies the package into a scratch directory with its own `CARGO_TARGET_DIR`,
builds cold and warm, then mutates one input at a time (content, touch, delete,
create, or an env set/unset). It records whether the script ran again and
whether the saved output bytes or directives changed. Every mutation is undone
and the warm state re-established between experiments. The caller's source tree
and target directory are never written to. Output is advisory: Obverse never
rewrites `build.rs`.

Exit codes: `0` no errors, `1` at least one mutation errored, `2` usage.

### `obverse doctor`

Prints host/kernel, Yama `ptrace_scope`, available seccomp actions, the
materialised shim path and the cgroup memory limit.

## Observation model

* **Attribution is process identity, not environment guessing.** A process is
  attributed to a package only if it is a `build-script-build` (or has been
  executed by one). `rustc` also carries `CARGO_PKG_NAME`; attributing on the
  environment alone would smear rustc's reads across packages, so it is not
  done.
* **Dirfds are resolved through `/proc/<pid>/fd/<n>`.** Relative `openat` and
  `fstatat` calls against a directory fd are resolved to the file they name,
  not to the cwd.
* **Missing paths are observations.** A probe or open that returns `ENOENT` is
  recorded with `presence: absent`, because a file appearing later can change
  the output.
* **Directory enumeration is a dependency on the directory**, not on each
  entry.
* **Environment is names only.** The shim observes `getenv`/`secure_getenv`
  and logs the name, whether it was present, and whether the secure variant was
  used. Values never enter the log, the report or a digest.
* **Bounded by construction.** Events cross a bounded channel. Overflow drops
  events, increments a counter and marks the report
  `complete: false` with an explicit `dropped-events` invalidation; capped
  per-package path sets likewise produce an invalidation instead of growing
  without bound.
* **Deterministic.** The report contains no pid, timestamp or address, and
  arrays are sorted by content, so the same build serialises to the same bytes
  and digest.

## Limits

* Linux x86_64 glibc only. The syscall table and seccomp arch check are
  x86_64-specific.
* Static or statically linked build scripts, non-glibc libcs, `LD_PRELOAD`
  stripping and setuid binaries make env coverage unavailable. That is reported
  honestly as `unavailable`/`partial`; rules are then `unknown`, not "excess".
* Syscalls that never reach the kernel (`getenv`) require the shim; files
  reached through mmap after `open` are still attributed to the `open`.
* A build script can deliberately evade observation (raw `int 0x80`, ptrace
  detection, closing the log fd). This is a development aid, not a security
  boundary.
* Two paths that are hard links or bind mounts are reported as the path the
  process used, not canonicalised to a single inode.
* `verify` needs an `--offline`-buildable package: it copies source but not
  `target`, and does not fetch dependencies.
* Counters (processes, events, dropped) are excluded from the digest because
  they vary between identical builds; the semantic observations are not.

## Documentation

* [docs/DESIGN.md](docs/DESIGN.md) — architecture and decisions.
* [docs/REGRESSIONS.md](docs/REGRESSIONS.md) — local regression models inspired
  by public issues, with the exact claims made and not made.
* [docs/MEASUREMENTS.md](docs/MEASUREMENTS.md) — fixture/mutation counts,
  memory and overhead measurements.
* [docs/NAME.md](docs/NAME.md) — provisional-name risk assessment.

## License

MIT OR Apache-2.0. Author: Mohamed Salahi
&lt;264395179+mohamedsalahi@users.noreply.github.com&gt;.
