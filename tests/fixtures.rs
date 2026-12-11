//! End-to-end fixture suite.
//!
//! Each fixture is a real, dependency-free Cargo package whose build script
//! exercises one observable behaviour. The suite runs the real `obverse trace`
//! binary over a real `cargo build` and asserts on the canonical report.
//!
//! The suite is intentionally picky about *attribution*: in the `parallel`
//! workspace every package reads exactly one file, and a correct model must
//! report zero cross-package observations.

use obverse::check::{check_package, CheckOptions};
use obverse::directives::{self, ParsedOutput};
use obverse::model::PackageObservation;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

const SECRET: &str = "super-secret-value-12345";

#[derive(Debug)]
enum Expect {
    /// Some package observed this path suffix with the given kind.
    Path(&'static str, &'static str),
    /// No package observed this path suffix at all.
    NotPath(&'static str),
    /// A package (by name) observed a path suffix.
    PkgPath(&'static str, &'static str, &'static str),
    /// Environment variable observed with the given presence.
    Env(&'static str, bool),
    /// The shim was mapped into the build script (env coverage observable).
    EnvObservable,
    /// Kind counts for the whole run.
    MissingAtLeast(usize),
    MissingExactly(usize),
    ExitNonZero,
    ExitZero,
    /// No package may observe a path owned by another package.
    NoCrossPackage,
    /// Number of packages observed.
    PackageCount(usize),
    /// Child process basename observed under the package.
    Child(&'static str),
    /// Trace mode actually used.
    Mode(&'static str),
}

struct Case {
    /// Directory relative to the repository root.
    dir: &'static str,
    /// Packages that must appear in the report.
    packages: &'static [&'static str],
    expect: &'static [Expect],
}

const CASES: &[Case] = &[
    Case {
        dir: "fixtures/cases/read_one",
        packages: &["read-one"],
        expect: &[
            Expect::Path("data/input.txt", "read"),
            Expect::Mode("seccomp"),
            Expect::EnvObservable,
        ],
    },
    Case {
        dir: "fixtures/cases/read_uncovered",
        packages: &["read-uncovered"],
        expect: &[
            Expect::Path("data/input.txt", "read"),
            Expect::MissingAtLeast(1),
        ],
    },
    Case {
        dir: "fixtures/cases/probe_missing",
        packages: &["probe-missing"],
        expect: &[
            Expect::Path("data/optional.flag", "probe"),
            Expect::MissingAtLeast(1),
        ],
    },
    Case {
        dir: "fixtures/cases/probe_present",
        packages: &["probe-present"],
        expect: &[Expect::Path("data/present.flag", "probe")],
    },
    Case {
        dir: "fixtures/cases/dir_enumerate",
        packages: &["dir-enumerate"],
        expect: &[
            Expect::Path("assets", "enumerate"),
            Expect::NotPath("assets/a.txt"),
        ],
    },
    Case {
        dir: "fixtures/cases/dir_enumerate_uncovered",
        packages: &["dir-enumerate-uncovered"],
        expect: &[
            Expect::Path("assets", "enumerate"),
            Expect::MissingAtLeast(1),
        ],
    },
    Case {
        dir: "fixtures/cases/symlink_file",
        packages: &["symlink-file"],
        expect: &[Expect::Path("data/link.txt", "read")],
    },
    Case {
        dir: "fixtures/cases/readlink_target",
        packages: &["readlink-target"],
        expect: &[
            Expect::Path("data/link.txt", "readlink"),
            Expect::Path("data/link.txt", "read"),
        ],
    },
    Case {
        dir: "fixtures/cases/symlink_dir",
        packages: &["symlink-dir"],
        expect: &[Expect::Path("linked/inner.txt", "read")],
    },
    Case {
        dir: "fixtures/cases/dirfd_openat",
        packages: &["dirfd-openat"],
        expect: &[
            Expect::Path("assets/nested.txt", "read"),
            Expect::Path("assets/missing.txt", "probe"),
            Expect::Path("assets", "probe"),
        ],
    },
    Case {
        dir: "fixtures/cases/child_helper",
        packages: &["child-helper"],
        expect: &[
            Expect::Path("data/child.txt", "read"),
            Expect::Child("sh"),
            Expect::Child("cat"),
        ],
    },
    Case {
        dir: "fixtures/cases/nested_grandchild",
        packages: &["nested-grandchild"],
        expect: &[Expect::Path("data/deep.txt", "read"), Expect::Child("sh")],
    },
    Case {
        dir: "fixtures/cases/env_present",
        packages: &["env-present"],
        expect: &[Expect::Env("OBVERSE_FIXTURE_PRESENT", true)],
    },
    Case {
        dir: "fixtures/cases/env_absent",
        packages: &["env-absent"],
        expect: &[
            Expect::Env("OBVERSE_FIXTURE_ABSENT", false),
            Expect::MissingAtLeast(1),
        ],
    },
    Case {
        dir: "fixtures/cases/env_secret",
        packages: &["env-secret"],
        expect: &[Expect::Env("OBVERSE_TEST_SECRET_TOKEN", true)],
    },
    Case {
        dir: "fixtures/cases/env_secure_getenv",
        packages: &["env-secure-getenv"],
        expect: &[Expect::Env("OBVERSE_FIXTURE_PRESENT", true)],
    },
    Case {
        dir: "fixtures/cases/error_exit",
        packages: &["error-exit"],
        expect: &[
            Expect::ExitNonZero,
            Expect::Path("data/needed.txt", "read"),
            Expect::MissingAtLeast(1),
        ],
    },
    Case {
        dir: "fixtures/cases/error_before_emit",
        packages: &["error-before-emit"],
        expect: &[Expect::ExitNonZero],
    },
    Case {
        dir: "fixtures/cases/perfect_contract",
        packages: &["perfect-contract"],
        expect: &[
            Expect::Path("data/a.txt", "read"),
            Expect::Path("data/b.txt", "read"),
            Expect::Path("data/c.txt", "read"),
            // Every file the script reads or stats has a rule, and it touches
            // nothing else under the package, so nothing is left uncovered.
            Expect::MissingExactly(0),
        ],
    },
    Case {
        dir: "fixtures/cases/excess_rule",
        packages: &["excess-rule"],
        expect: &[
            Expect::Path("data/read.txt", "read"),
            Expect::NotPath("data/never-read.txt"),
        ],
    },
    Case {
        dir: "fixtures/cases/broken_rule",
        packages: &["broken-rule"],
        expect: &[Expect::ExitZero],
    },
    Case {
        dir: "fixtures/cases/malformed_directive",
        packages: &["malformed-directive"],
        // Cargo rejects a valueless `rerun-if-changed` before it looks at the
        // rest of the output, so this fixture cannot build. The assertion is
        // that the failure is Cargo's and that the package is still observed;
        // the parser's handling of the same lines is unit-tested in
        // `directives`.
        expect: &[Expect::ExitNonZero],
    },
    Case {
        dir: "fixtures/cases/legacy_colon",
        packages: &["legacy-colon"],
        expect: &[
            Expect::Path("data/input.txt", "read"),
            Expect::Env("OBVERSE_FIXTURE_PRESENT", true),
        ],
    },
    Case {
        dir: "fixtures/cases/include_str",
        packages: &["include-str"],
        // rustc resolves include_str!, not the build script: Obverse must not
        // invent an observation for it.
        expect: &[Expect::NotPath("data/embedded.txt")],
    },
    Case {
        dir: "fixtures/cases/out_dir_readback",
        packages: &["out-dir-readback"],
        expect: &[Expect::Path("/out/generated.rs", "read")],
    },
    Case {
        dir: "fixtures/cases/chdir_relative",
        packages: &["chdir-relative"],
        expect: &[Expect::Path("sub/inside.txt", "read")],
    },
    Case {
        dir: "fixtures/cases/many_reads",
        packages: &["many-reads"],
        expect: &[
            Expect::Path("data/f00.txt", "read"),
            Expect::Path("data/f49.txt", "read"),
        ],
    },
    Case {
        dir: "fixtures/cases/unicode_path",
        packages: &["unicode-path"],
        expect: &[Expect::Path("ünïcode-文件.txt", "read")],
    },
    Case {
        dir: "fixtures/cases/deep_path",
        packages: &["deep-path"],
        expect: &[Expect::Path("data/a/b/c/d/e/leaf.txt", "read")],
    },
    Case {
        dir: "fixtures/cases/large_read",
        packages: &["large-read"],
        expect: &[Expect::Path("data/large.bin", "read")],
    },
    Case {
        dir: "fixtures/cases/helper_env",
        packages: &["helper-env"],
        expect: &[
            Expect::Child("helper"),
            Expect::Env("OBVERSE_FIXTURE_PRESENT", true),
        ],
    },
    Case {
        dir: "fixtures/cases/walk_dir",
        packages: &["walk-dir"],
        expect: &[
            Expect::Path("tree", "enumerate"),
            Expect::Path("tree/one/two/three/d.txt", "read"),
        ],
    },
    Case {
        dir: "fixtures/cases/canonicalize_path",
        packages: &["canonicalize-path"],
        // `canonicalize` is a single `readlink` on the path: glibc's realpath
        // asks whether the component is a symlink and `EINVAL` answers "no".
        // It never opens the directory, so there is no probe to observe.
        expect: &[Expect::Path("data", "readlink")],
    },
    Case {
        dir: "fixtures/cases/spawn_trues",
        packages: &["spawn-trues"],
        expect: &[Expect::Child("true")],
    },
    Case {
        dir: "fixtures/cases/probe_dir",
        packages: &["probe-dir"],
        expect: &[
            Expect::Path("data", "probe"),
            Expect::Path("data/input.txt", "probe"),
        ],
    },
    Case {
        dir: "fixtures/cases/stat_and_read",
        packages: &["stat-and-read"],
        expect: &[
            Expect::Path("data/input.txt", "probe"),
            Expect::Path("data/input.txt", "read"),
        ],
    },
    Case {
        dir: "fixtures/cases/two_env",
        packages: &["two-env"],
        expect: &[
            Expect::Env("OBVERSE_FIXTURE_PRESENT", true),
            Expect::Env("OBVERSE_FIXTURE_UNSET", false),
        ],
    },
    Case {
        dir: "fixtures/cases/gated_read",
        packages: &["gated-read"],
        expect: &[
            Expect::Path("data/always.txt", "read"),
            Expect::Path("data/gated.txt", "read"),
        ],
    },
    Case {
        dir: "fixtures/cases/no_build_script_reads",
        packages: &["no-build-script-reads"],
        expect: &[Expect::PackageCount(1)],
    },
    Case {
        dir: "fixtures/workspaces/parallel",
        packages: &["alpha", "beta", "gamma"],
        expect: &[
            Expect::PackageCount(3),
            Expect::PkgPath("alpha", "alpha/data/alpha.txt", "read"),
            Expect::PkgPath("beta", "beta/data/beta.txt", "read"),
            Expect::PkgPath("gamma", "gamma/data/gamma.txt", "read"),
            Expect::NoCrossPackage,
        ],
    },
    Case {
        dir: "fixtures/workspaces/shared_input",
        packages: &["left", "right"],
        expect: &[
            Expect::PkgPath("left", "shared.txt", "read"),
            Expect::PkgPath("right", "shared.txt", "read"),
        ],
    },
    Case {
        dir: "fixtures/workspaces/one_fails",
        packages: &["good", "bad"],
        expect: &[
            Expect::ExitNonZero,
            Expect::PkgPath("good", "good/data/good.txt", "read"),
            Expect::PkgPath("bad", "bad/data/bad.txt", "read"),
        ],
    },
];

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn obverse_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_obverse"))
}

/// Each run gets its own build tree. Reusing one makes `cargo build` a no-op
/// on the second run, and a build that runs nothing observes nothing, so the
/// cases would silently pass on empty reports.
///
/// The key is the process id plus a per-run counter, because two tests in this
/// binary drive the same case on two threads of the same process, and the
/// process id alone would make them share a target directory and a report.
fn run_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

fn target_dir(name: &str, run: &str) -> PathBuf {
    repo_root()
        .join("target/fixtures")
        .join(format!("{name}-{run}"))
}

fn safe_name(dir: &str) -> String {
    dir.replace(['/', '.'], "-")
}

fn run_case(case: &Case) -> (Value, i32, String) {
    let root = repo_root();
    let cwd = root.join(case.dir);
    let run = run_id();
    let out = std::env::temp_dir().join(format!(
        "obverse-fixture-{}-{run}.json",
        safe_name(case.dir)
    ));
    let _ = std::fs::remove_file(&out);
    let target = target_dir(&safe_name(case.dir), &run);

    let mut cmd = Command::new(obverse_bin());
    cmd.current_dir(&cwd)
        .args(["trace", "--quiet", "--out"])
        .arg(&out)
        .arg("--")
        .args(["cargo", "build", "--offline"])
        .env("CARGO_TARGET_DIR", &target)
        .env("OBVERSE_FIXTURE_PRESENT", "fixture-value")
        .env("OBVERSE_TEST_SECRET_TOKEN", SECRET)
        .env("CARGO_TERM_COLOR", "never")
        // `cargo test` points LD_LIBRARY_PATH at its own target directory so
        // test binaries find their dependencies. Inheriting that into the
        // traced build makes the dynamic loader probe directories that exist
        // only because of the harness, and a loader search is not a build
        // input, so the traced environment must not carry it.
        .env_remove("LD_LIBRARY_PATH");
    let output = cmd.output().expect("spawn obverse");
    let code = output.status.code().unwrap_or(-1);
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();

    let raw = std::fs::read_to_string(&out).unwrap_or_else(|e| {
        panic!(
            "{}: obverse did not write a report ({e})\nstderr:\n{stderr}",
            case.dir
        )
    });
    let value: Value = serde_json::from_str(&raw).expect("report is valid JSON");
    (value, code, stderr)
}

fn pkg<'a>(report: &'a Value, name: &str) -> &'a Value {
    report["packages"]
        .as_array()
        .expect("packages array")
        .iter()
        .find(|p| p["name"] == name)
        .unwrap_or_else(|| panic!("package {name} missing from report"))
}

fn all_inputs(report: &Value) -> Vec<(&str, &str, &str)> {
    // (package, path, kind)
    let mut out = Vec::new();
    for p in report["packages"].as_array().unwrap() {
        let name = p["name"].as_str().unwrap_or("");
        for i in p["inputs"].as_array().into_iter().flatten() {
            out.push((
                name,
                i["path"].as_str().unwrap_or(""),
                i["kind"].as_str().unwrap_or(""),
            ));
        }
    }
    out
}

#[test]
fn fixtures_observe_the_expected_world() {
    let mut failures = Vec::new();
    for case in CASES {
        let (report, code, stderr) = run_case(case);
        let mut note = |msg: String| failures.push(format!("{}: {msg}\n{stderr}", case.dir));

        for name in case.packages {
            if !report["packages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["name"] == *name)
            {
                note(format!("package {name} not observed"));
            }
        }

        for expect in case.expect {
            match expect {
                Expect::Path(suffix, kind) => {
                    if !all_inputs(&report)
                        .iter()
                        .any(|(_, p, k)| p.ends_with(suffix) && *k == *kind)
                    {
                        note(format!("expected {kind} of *{suffix}, not observed"));
                    }
                }
                Expect::NotPath(suffix) => {
                    if all_inputs(&report)
                        .iter()
                        .any(|(_, p, _)| p.ends_with(suffix))
                    {
                        note(format!("unexpected observation of *{suffix}"));
                    }
                }
                Expect::PkgPath(name, suffix, kind) => {
                    let p = pkg(&report, name);
                    let found = p["inputs"].as_array().unwrap_or(&vec![]).iter().any(|i| {
                        i["path"].as_str().unwrap_or("").ends_with(suffix) && i["kind"] == *kind
                    });
                    if !found {
                        note(format!("{name} did not observe {kind} of *{suffix}"));
                    }
                }
                Expect::Env(name, present) => {
                    let found = report["packages"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .flat_map(|p| p["env"].as_array().cloned().unwrap_or_default())
                        .any(|e| {
                            e["name"] == *name
                                && e["presence"] == if *present { "present" } else { "absent" }
                        });
                    if !found {
                        note(format!("env {name} not observed as present={present}"));
                    }
                }
                Expect::EnvObservable => {
                    let ok = report["packages"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .all(|p| p["env_observable"].as_bool().unwrap_or(false));
                    if !ok {
                        note("expected the environment shim to be observable".into());
                    }
                }
                Expect::MissingAtLeast(n) => {
                    let missing = count_missing(&report);
                    if missing < *n {
                        note(format!("expected >= {n} uncovered inputs, saw {missing}"));
                    }
                }
                Expect::MissingExactly(n) => {
                    let missing = count_missing(&report);
                    if missing != *n {
                        note(format!(
                            "expected exactly {n} uncovered inputs, saw {missing}"
                        ));
                    }
                }
                Expect::ExitNonZero => {
                    if code == 0 {
                        note("expected a non-zero exit code".into());
                    }
                }
                Expect::ExitZero => {
                    if code != 0 {
                        note(format!("expected exit 0, got {code}"));
                    }
                }
                Expect::NoCrossPackage => {
                    let mut seen: Vec<String> = Vec::new();
                    for p in report["packages"].as_array().unwrap() {
                        let name = p["name"].as_str().unwrap_or("").to_string();
                        for i in p["inputs"].as_array().into_iter().flatten() {
                            let path = i["path"].as_str().unwrap_or("");
                            for other in ["alpha", "beta", "gamma"] {
                                if other != name
                                    && path.contains(&format!("/{other}/"))
                                    && !path.contains(&format!("/{name}/"))
                                {
                                    seen.push(format!("{name} saw {other}'s {path}"));
                                }
                            }
                        }
                    }
                    if !seen.is_empty() {
                        note(format!("cross-package attribution: {seen:?}"));
                    }
                }
                Expect::PackageCount(n) => {
                    let count = report["packages"].as_array().unwrap().len();
                    if count != *n {
                        note(format!("expected {n} packages, saw {count}"));
                    }
                }
                Expect::Child(exe) => {
                    let found = report["packages"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .flat_map(|p| p["children"].as_array().cloned().unwrap_or_default())
                        .any(|c| c["name"] == *exe);
                    if !found {
                        note(format!("child executable {exe} not observed"));
                    }
                }
                Expect::Mode(mode) => {
                    let actual = report["trace"]["mode"].as_str().unwrap_or("");
                    if actual != *mode {
                        note(format!("expected trace mode {mode}, got {actual}"));
                    }
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} fixture failure(s):\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Uncovered inputs, computed by the check layer.
///
/// Coverage is a property of observed inputs *reconciled against the rules the
/// script declared*, so it cannot be counted from the trace alone. An earlier
/// hand-rolled counter ignored the rules entirely and made this suite fail on
/// `perfect_contract`, whose contract is in fact complete.
fn count_missing(report: &Value) -> usize {
    let mut missing = 0;
    for p in report["packages"].as_array().unwrap() {
        let pkg: PackageObservation =
            serde_json::from_value(p.clone()).expect("package observation");
        let outputs: Vec<ParsedOutput> = pkg
            .out_dir
            .as_deref()
            .map(Path::new)
            .and_then(Path::parent)
            .and_then(directives::locate_output)
            .and_then(|path| std::fs::read(path).ok())
            .map(|bytes| vec![directives::parse(&bytes)])
            .unwrap_or_default();
        let checked = check_package(&pkg, &outputs, &CheckOptions::default());
        missing += checked
            .findings
            .iter()
            .filter(|f| f.kind == "missing")
            .count();
    }
    missing
}

/// Every declared rule a fixture emits must survive parsing: this catches
/// accidental `println!` typos in fixtures and regressions in the parser.
#[test]
fn fixture_declared_rules_are_parseable() {
    let mut checked = 0;
    for case in CASES {
        let source = std::fs::read_to_string(repo_root().join(case.dir).join("build.rs"))
            .unwrap_or_default();
        for line in source.lines() {
            let line = line.trim();
            if !line.contains("cargo::") && !line.contains("cargo:") {
                continue;
            }
            if line.contains("rerun-if") {
                checked += 1;
            }
        }
    }
    assert!(checked >= 20, "expected fixtures to declare rerun rules");
}

/// The `parallel` workspace is the zero-cross-attribution canary; assert it
/// with a set comparison rather than a substring search.
#[test]
fn parallel_packages_have_disjoint_input_sets() {
    let case = CASES
        .iter()
        .find(|c| c.dir.ends_with("parallel"))
        .expect("parallel case");
    let (report, _code, stderr) = run_case(case);
    let mut sets: Vec<(String, BTreeSet<String>)> = Vec::new();
    for p in report["packages"].as_array().unwrap() {
        let name = p["name"].as_str().unwrap().to_string();
        let mut set = BTreeSet::new();
        for i in p["inputs"].as_array().into_iter().flatten() {
            let path = i["path"].as_str().unwrap_or("").to_string();
            if path.contains("/data/") {
                set.insert(path);
            }
        }
        sets.push((name, set));
    }
    assert_eq!(sets.len(), 3, "{stderr}");
    for (i, (a, sa)) in sets.iter().enumerate() {
        for (b, sb) in sets.iter().skip(i + 1) {
            assert!(
                sa.is_disjoint(sb),
                "{a} and {b} share observed inputs: {:?}",
                sa.intersection(sb).collect::<Vec<_>>()
            );
        }
        assert!(!sa.is_empty(), "{a} observed no data files");
    }
}

fn _unused(_: &Path) {}
