
fn main() {
    let canonical = std::fs::canonicalize("data").unwrap_or_default();
    println!("cargo::rustc-env=FIXTURE_CANON={}", canonical.display());
}
