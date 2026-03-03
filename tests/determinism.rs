//! The same build must serialise to the same semantic report, twice.

use obverse::report::{digest_of, TraceReport};
use serde_json::Value;
use std::path::PathBuf;
use std::process::Command;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn run(out: &std::path::Path, target: &std::path::Path) -> Value {
    let _ = std::fs::remove_dir_all(target);
    let output = Command::new(env!("CARGO_BIN_EXE_obverse"))
        .current_dir(root().join("fixtures/cases/read_one"))
        .args(["trace", "--quiet", "--out"])
        .arg(out)
        .args(["--", "cargo", "build", "--offline"])
        .env("CARGO_TARGET_DIR", target)
        .env("CARGO_TERM_COLOR", "never")
        // Keep the harness's own library search path out of the traced build:
        // two runs must differ only in what the build does, not in what the
        // test process happens to export.
        .env_remove("LD_LIBRARY_PATH")
        .output()
        .expect("spawn obverse trace");
    assert!(
        output.status.success(),
        "trace failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&std::fs::read(out).expect("report")).expect("valid JSON")
}

#[test]
fn two_cold_runs_produce_the_same_digest_and_semantics() {
    let dir = root().join("target/determinism");
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("target");
    let a = run(&dir.join("a.json"), &target);
    let b = run(&dir.join("b.json"), &target);

    assert_eq!(a["digest"], b["digest"], "digest must be deterministic");
    assert_eq!(a["packages"], b["packages"], "observations must match");
    assert_eq!(a["trace"]["mode"], b["trace"]["mode"]);
    assert_eq!(a["trace"]["env_coverage"], b["trace"]["env_coverage"]);
    assert_eq!(a["trace"]["complete"], true);

    // The digest must be a function of the semantic body, not a constant.
    // Recomputing it is the only meaningful check on a saved report: the
    // stored `digest` field does not move when the body is edited.
    let mut body: TraceReport =
        serde_json::from_value(a.clone()).expect("the report parses as a TraceReport");
    assert_eq!(
        digest_of(&body),
        a["digest"].as_str().unwrap(),
        "the saved digest must match its own body"
    );
    body.packages[0].inputs[0].path = "/tampered".to_string();
    assert_ne!(
        digest_of(&body),
        a["digest"].as_str().unwrap(),
        "digest must depend on observations"
    );
}
