
fn main() {
    // The value must never reach a report; only the name may.
    println!("cargo::rerun-if-env-changed=OBVERSE_TEST_SECRET_TOKEN");
    let v = std::env::var("OBVERSE_TEST_SECRET_TOKEN").unwrap_or_default();
    println!("cargo::rustc-env=FIXTURE_SECRET_LEN={}", v.len());
}
