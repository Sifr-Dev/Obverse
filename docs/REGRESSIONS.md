# Local regressions inspired by public issues

These fixtures model **shapes of failure** reported publicly. They are written
from scratch: tiny synthetic crates that reproduce the structural mistake, not
the upstream source. Obverse has **not** run against the upstream repositories,
and nothing here is evidence about those projects' current code. The upstream
issues are cited only to explain why the shape matters.

## Floresta #1519 — a directive that points outside the package

<https://github.com/vinteumorg/Floresta/issues/1519>

The reported shape: `bin/florestad/build.rs` emitted

```rust
println!("cargo:rerun-if-changed=../.git/HEAD");
```

Cargo resolves `rerun-if-changed` relative to the package directory. After the
crate moved from the repository root to `bin/florestad/`, that path named
`bin/.git/HEAD`, which does not exist, while the intended `.git/HEAD` sat one
level higher. Cargo treats a missing watched file as changed, so the script
reran on every build; the reporter measured roughly 0.9 s of avoidable no-op
time per build.

Local model: `fixtures/regressions/floresta_1519/`

```
floresta_1519/
├── .git/HEAD                     # the file the author meant
└── bin/florestad/
    ├── Cargo.toml
    └── build.rs                  # rerun-if-changed=../.git/HEAD
```

`../.git/HEAD` from `bin/florestad` is `bin/.git/HEAD` (missing).

What Obverse demonstrates: after a trace of this package, `obverse check`
reports the rule as **`broken`** — "declared path does not exist at check
time" — instead of silently treating the rebuild as intended. Mutation
verification is not needed to see the defect, because the contract is already
provably unsatisfiable at the path level.

What it does **not** demonstrate: that Floresta's build is currently broken, or
that the upstream fix is any particular one. The correct fix (watch the refs,
drop the directive, or use a git-metadata crate) is a product decision, not
something this fixture decides.

## miniextendr #1738 — no file rule on the error path

<https://github.com/A2-ai/miniextendr/issues/1738>

The reported shape: a build-time lint printed
`cargo::rerun-if-env-changed=MINIEXTENDR_LINT` before doing work, but printed
`cargo::rerun-if-changed=<source>` only on the success path. A parse error
returned early, leaving only the env rule. Cargo then had no file trigger, so
the cached "failed to parse" warning replayed on every build until `build.rs`
was touched or the env var changed.

Local model: `fixtures/regressions/miniextendr_1738/`

The build script reads `src/broken.rs`, prints the env rule first, and returns
before emitting a file rule when the source contains a marker. The package
therefore fails the build **and** leaves the file it read undeclared.

The failure lands where Cargo can still record the contract: the script returns
successfully with the environment rule alone, and the crate fails to compile
because the script never wrote the file `src/lib.rs` includes. A build script
that exits non-zero is the other shape, and Cargo does not save its output at
all, so `check` would have no rule set to reconcile against.

What Obverse demonstrates: `obverse trace` of the failing build records the
read of `src/broken.rs` and the saved output carries only the env rule;
`obverse check --build-failed` reports the file as a **`missing`** input with
the suggestion to declare it, and treats the env rule as covered. This is the
error-path contract gap made visible, which is exactly the review question the
upstream issue describes.

What it does **not** demonstrate: that miniextendr's current code still has the
gap, or that its fix matches this fixture.

## Why these two shapes

They sit at opposite ends of the contract:

* Floresta #1519 is *over-declaration of a non-existent path*: the rule exists
  but can never be satisfied, so the cache is disabled continuously.
* miniextendr #1738 is *under-declaration on an error path*: the input was
  read, but the rule that would invalidate the cache was never printed.

Together they justify the two halves of `check`: `broken` rules and `missing`
observations. Both are covered by `tests/regressions.rs` and included in the
hosted CI run.
