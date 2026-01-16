
fn main() {
    println!("cargo::rerun-if-env-changed=OBVERSE_FIXTURE_PRESENT");
    let v = std::env::var("OBVERSE_FIXTURE_PRESENT").unwrap_or_default();
    println!("cargo::rustc-env=FIXTURE_ENV_LEN={}", v.len());
}
