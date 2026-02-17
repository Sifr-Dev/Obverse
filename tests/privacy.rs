//! The environment value must never reach a report, a log or a digest.

use serde_json::Value;
use std::path::PathBuf;
use std::process::Command;

const SECRET: &str = "obverse-privacy-canary-9f3c1d7e";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn secret_values_never_appear_in_the_report() {
    let dir = root().join("target/privacy");
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("report.json");
    let _ = std::fs::remove_file(&out);
    // A reused build tree would leave the build script unrun, and a build that
    // runs nothing looks up no variable.
    let target = dir.join(format!("target-{}", std::process::id()));

    let output = Command::new(env!("CARGO_BIN_EXE_obverse"))
        .current_dir(root().join("fixtures/cases/env_secret"))
        .args(["trace", "--out"])
        .arg(&out)
        .args(["--", "cargo", "build", "--offline"])
        .env("CARGO_TARGET_DIR", &target)
        .env("OBVERSE_TEST_SECRET_TOKEN", SECRET)
        .env("CARGO_TERM_COLOR", "never")
        .output()
        .expect("spawn obverse trace");
    assert!(
        output.status.success(),
        "trace failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let raw = std::fs::read_to_string(&out).expect("report");
    assert!(
        !raw.contains(SECRET),
        "the secret value leaked into the report"
    );
    assert!(
        !String::from_utf8_lossy(&output.stderr).contains(SECRET),
        "the secret value leaked into stderr"
    );

    let report: Value = serde_json::from_str(&raw).unwrap();
    let envs: Vec<&Value> = report["packages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|p| p["env"].as_array().cloned().unwrap_or_default())
        .collect::<Vec<_>>()
        .leak()
        .iter()
        .collect();
    let named = envs
        .iter()
        .find(|e| e["name"] == "OBVERSE_TEST_SECRET_TOKEN")
        .expect("the name must be observed");
    assert_eq!(named["presence"], "present");
    for e in &envs {
        assert!(e.get("value").is_none(), "env observations carry no value");
        assert!(e.get("secure").is_some());
    }
}
