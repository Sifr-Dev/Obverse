//! Local regression models for two public bug shapes.
//!
//! These are synthetic crates written from scratch, not reproductions of the
//! upstream projects. See docs/VERIFICATION.md for the exact claim boundary.

use serde_json::Value;
use std::path::PathBuf;
use std::process::Command;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn obverse() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_obverse"))
}

/// Each run gets its own build tree. A reused tree makes the second run find a
/// warm build: Cargo then replays the build-script output instead of running
/// the script, and the observations this suite asserts on never happen.
fn target(name: &str) -> PathBuf {
    root()
        .join("target/regressions")
        .join(format!("{name}-{}", std::process::id()))
}

fn report_path(name: &str) -> PathBuf {
    root()
        .join("target/regressions")
        .join(format!("{name}.json"))
}

/// Trace `cwd` with `cargo build --offline` and return the exit code.
fn trace(name: &str, cwd: &PathBuf) -> i32 {
    let out = report_path(&format!("{name}-trace"));
    let _ = std::fs::remove_file(&out);
    let output = Command::new(obverse())
        .current_dir(cwd)
        .args(["trace", "--quiet", "--out"])
        .arg(&out)
        .args(["--", "cargo", "build", "--offline"])
        .env("CARGO_TARGET_DIR", target(name))
        .env("CARGO_TERM_COLOR", "never")
        // `cargo test` points LD_LIBRARY_PATH at its own target directory.
        // The dynamic loader's search path is not a build input, so the traced
        // build must not inherit the harness's.
        .env_remove("LD_LIBRARY_PATH")
        .output()
        .expect("spawn obverse trace");
    assert!(
        out.is_file(),
        "trace wrote no report: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.status.code().unwrap_or(-1)
}

fn check(name: &str, build_failed: bool) -> (i32, Value) {
    let trace = report_path(&format!("{name}-trace"));
    let json = report_path(&format!("{name}-check"));
    let _ = std::fs::remove_file(&json);
    let mut cmd = Command::new(obverse());
    cmd.args(["check", "--report"])
        .arg(&trace)
        .arg("--from-target-dir")
        .arg(target(name))
        .arg("--json-out")
        .arg(&json);
    if build_failed {
        cmd.arg("--build-failed");
    }
    let output = cmd.output().expect("spawn obverse check");
    let raw = std::fs::read(&json).unwrap_or_else(|e| {
        panic!(
            "check wrote no report ({e}); stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    (
        output.status.code().unwrap_or(-1),
        serde_json::from_slice(&raw).expect("check report is JSON"),
    )
}

fn findings<'a>(report: &'a Value, kind: &str) -> Vec<&'a Value> {
    report["packages"]
        .as_array()
        .expect("packages")
        .iter()
        .flat_map(|p| p["findings"].as_array().into_iter().flatten())
        .filter(|f| f["kind"] == kind)
        .collect()
}

/// Floresta #1519 shape: a relative rule points outside the package after the
/// crate moves down a directory level, so it names a missing path.
#[test]
fn floresta_shape_reports_a_broken_rule() {
    let cwd = root().join("fixtures/regressions/floresta_1519/bin/florestad");
    let code = trace("floresta", &cwd);
    assert_eq!(code, 0, "the model package builds successfully");

    let (exit, report) = check("floresta", false);
    let broken = findings(&report, "broken");
    assert!(
        broken.iter().any(|f| f["subject"]
            .as_str()
            .map(|s| s.contains("../.git/HEAD"))
            .unwrap_or(false)),
        "expected ../.git/HEAD to be reported broken; findings: {report:#}"
    );
    assert_eq!(
        exit, 0,
        "a warning-level broken rule is not a build failure"
    );
    assert_eq!(report["build_failed"], false);
}

/// miniextendr #1738 shape: the error path read a file but emitted only the
/// env rule, so the file is an undeclared input of a failing build.
#[test]
fn miniextendr_shape_reports_a_missing_input_on_the_error_path() {
    let cwd = root().join("fixtures/regressions/miniextendr_1738");
    let code = trace("miniextendr", &cwd);
    assert_ne!(code, 0, "the model build fails on purpose");

    let (exit, report) = check("miniextendr", true);
    let missing = findings(&report, "missing");
    assert!(
        missing.iter().any(|f| f["subject"]
            .as_str()
            .map(|s| s.ends_with("src/broken.rs"))
            .unwrap_or(false)),
        "expected src/broken.rs to be reported missing; findings: {report:#}"
    );
    assert_eq!(report["build_failed"], true);
    assert_eq!(exit, 1, "an undeclared read is an error-level finding");
    assert_eq!(report["verdict"], "needs_attention");
}
