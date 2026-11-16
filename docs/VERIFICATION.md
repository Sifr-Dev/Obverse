# Verification

**English** | [العربية](ar/VERIFICATION.md)

This document states what is tested, how it is tested, and what the result is
allowed to claim.

## Test layers

The suite has four layers.

### Unit tests

Twenty-five tests cover the parts that can be decided without a live build:

| Module | Tests | Subject |
| --- | ---: | --- |
| `check` | 8 | coverage, directory rules, suppression, env status, broken rules |
| `directives` | 5 | both spellings, noise, empty values, CRLF and NUL, content digests |
| `model` | 4 | deduplication, presence merging, path caps, write separation |
| `util` | 2 | lexical normalisation and containment |
| `verify` | 2 | package id matching and automatic mutation choice |
| `trace::bpf` | 2 | filter shape and one trace return per traced syscall |
| `trace` | 2 | scratch directory derivation and instrumentation exclusion |

### Live fixtures

`tests/fixtures.rs` runs the real `obverse` binary over real
`cargo build --offline` runs for 42 cases: 39 single-package cases and 3
workspace cases. Each case gets its own target directory, because a reused tree
makes the second build a no-op and a build that runs nothing observes nothing.

The cases cover:

* a declared read and an undeclared read;
* a probe of a missing file and a probe of a present file;
* directory enumeration with and without a covering rule;
* a symlinked file, a symlinked directory, and a readlink target;
* relative `openat` through a directory fd;
* child and grandchild processes;
* present, absent and `secure_getenv` environment lookups;
* a build script that exits non-zero before and after emitting directives;
* a complete contract and an excess rule;
* a broken rule and a malformed directive;
* the legacy single-colon spelling;
* `include_str!` that rustc resolves and the build script does not;
* a read from `OUT_DIR`;
* `chdir` followed by a relative read;
* many reads, a deep path, a large read and a Unicode path;
* directory walking and repeated child spawns;
* a package with no build script;
* parallel packages with disjoint input sets;
* two packages sharing one input;
* a failing workspace member that does not poison its sibling.

Two further fixture tests assert that every fixture directive survives parsing
and that the parallel workspace has no cross-package attribution.

### Regression models

`tests/regressions.rs` models two public bug shapes with small synthetic crates
written from scratch. They are not reproductions of the upstream projects, and
they make no claim about those projects' current code.

**Floresta #1519 shape.** A build script declares
`cargo::rerun-if-changed=../.git/HEAD`. Cargo resolves that relative to the
package directory. After the crate moves to `bin/florestad/`, the rule names
`bin/.git/HEAD`, which does not exist, while the intended file is one level
higher. Cargo treats a missing watched path as changed, so the script reruns on
every build. `obverse check` reports the rule as `broken`.

**miniextendr #1738 shape.** A build script prints
`cargo::rerun-if-env-changed=MINIEXTENDR_LINT`, reads `src/broken.rs`, and
returns before printing a file rule when the source contains a marker. The
script succeeds and the crate fails to compile because the expected file was
never written. `obverse trace` records the read, the saved output carries only
the environment rule, and `obverse check --build-failed` reports the file as a
`missing` input.

The two shapes sit at opposite ends of the contract. One declares a path that
can never be satisfied. The other reads a file and never declares it.

### Determinism and privacy

* `tests/determinism.rs` runs the same cold build twice and asserts that the
  report digest, package observations, trace mode, environment coverage and
  completeness match. It also recomputes the digest from the saved body and
  shows that editing an observation changes it.
* `tests/privacy.rs` runs `fixtures/cases/env_secret` with a known secret value
  and asserts that the value appears in neither the report nor stderr, that the
  variable name is observed, and that environment observations carry no value
  field.

### Mutation matrix

`scripts/mutation-matrix.py` drives `obverse verify` against
`fixtures/matrix`, which has 100 declared files and 100 neutral files. Every
declared mutation must rerun the script and change its output. Every neutral
mutation must produce no rerun and no output change. Anything else is a
counter-example and the script exits non-zero.

## Running the suite

```bash
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked -- --test-threads=1
python3 scripts/mutation-matrix.py
```

The live tests require ptrace, a working `cc` for the environment shim, and
`cargo build --offline` support for the fixture packages. The hosted Ubuntu
24.04 CI job runs the same commands.

## Worked example

The claim is narrow enough to demonstrate end to end. The project below is a
real Cargo package with one build script. The build script reads
`data/input.txt` and embeds its contents in the crate.

```bash
mkdir -p demo/src demo/data
cd demo

cat > Cargo.toml <<'EOF'
[package]
name = "demo"
version = "0.1.0"
edition = "2021"
build = "build.rs"
EOF

cat > src/lib.rs <<'EOF'
pub fn build_tag() -> &'static str {
    env!("DEMO_TAG")
}
EOF

printf 'release-2026\n' > data/input.txt

cat > build.rs <<'EOF'
fn main() {
    let input = std::fs::read_to_string("data/input.txt").unwrap_or_default();
    println!("cargo::rustc-env=DEMO_TAG={}", input.trim());
}
EOF
```

The first build declares no rule for the file it reads.

```bash
obverse trace --out report.json -- cargo build --offline
obverse check --report report.json --from-target-dir target
```

```text
   Compiling demo v0.1.0 (/tmp/opencode/obverse-demo-docs/demo)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.23s
obverse: traced `cargo build --offline` (mode seccomp, env full, 3400 events, 73 processes, 1 packages)
  demo                            23 inputs (9 probes),   0 env names, children: [-]
  report: report.json
  digest: ef650c40938f1c14f3507b1e0e0ca9553f7ed0f8c03bbe44d10f52b009c1685c
obverse check: 1 package(s), 1 missing, 0 excess, 0 broken, 0 unknown
  suppressed: 14 system paths, 0 toolchain/registry paths, 7 self-generated paths (not reported as missing rules)

  demo [needs_attention]  23 inputs, 0 covered, 0 rules
    error  missing  /tmp/opencode/obverse-demo-docs/demo/data/input.txt: file content was read; path was touched
           suggestion: cargo::rerun-if-changed=data/input.txt

  verdict: needs_attention (digest e2504624cc8048f4)
```

The check exits 1 and names the undeclared file. The same project now declares
it.

```bash
cat > build.rs <<'EOF'
fn main() {
    println!("cargo::rerun-if-changed=data/input.txt");
    let input = std::fs::read_to_string("data/input.txt").unwrap_or_default();
    println!("cargo::rustc-env=DEMO_TAG={}", input.trim());
}
EOF

obverse trace --out report-declared.json -- cargo build --offline
obverse check --report report-declared.json --from-target-dir target
```

```text
   Compiling demo v0.1.0 (/tmp/opencode/obverse-demo-docs/demo)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.23s
obverse: traced `cargo build --offline` (mode seccomp, env full, 3358 events, 68 processes, 1 packages)
  demo                            23 inputs (9 probes),   0 env names, children: [-]
  report: report-declared.json
  digest: ef650c40938f1c14f3507b1e0e0ca9553f7ed0f8c03bbe44d10f52b009c1685c
obverse check: 1 package(s), 0 missing, 0 excess, 0 broken, 0 unknown
  suppressed: 14 system paths, 0 toolchain/registry paths, 7 self-generated paths (not reported as missing rules)

  demo [clean]  23 inputs, 2 covered, 1 rules

  verdict: clean (digest 8b0099cb9609c451)
```

The observations are identical between the two runs. The contract is not: the
first run leaves the read uncovered, the second covers it. That is the whole
product.

## What the suite does not prove

* It does not prove that every possible build script is observed correctly. The
  fixture set is a sample of behaviours, not an exhaustive model of Linux.
* It does not prove that a package's build is reproducible, hermetic or safe.
* It does not validate the upstream projects named in the regression models.
* It does not prove that an `excess` rule is wrong. A rule can be correct for a
  platform or feature configuration that the run did not exercise.
* It does not make a build script trustworthy. A script can evade observation
  deliberately. See [LIMITS.md](LIMITS.md).

## Current results

The commands above were run on the development host with `obverse` built by
`cargo build --release`.

`cargo fmt --all -- --check` exits 0. `cargo clippy --locked --all-targets --
-D warnings` exits 0. `cargo test --locked -- --test-threads=1` reports 32
passed and 0 failed:

| Target | Passed |
| --- | ---: |
| `src/lib.rs` unit tests | 25 |
| `tests/determinism.rs` | 1 |
| `tests/fixtures.rs` | 3 |
| `tests/privacy.rs` | 1 |
| `tests/regressions.rs` | 2 |

`python3 scripts/mutation-matrix.py` reports 200 mutations in 12.3s: 100
changing, 0 output-neutral, 100 ignored and 0 errors. The baseline seed was
deterministic (`nondeterministic=False`).
