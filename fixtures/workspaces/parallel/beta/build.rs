
fn main() {
    // Each package reads exactly one file, its own. A correct attribution
    // model reports zero cross-package observations.
    println!("cargo::rerun-if-changed=data/beta.txt");
    let body = std::fs::read_to_string("data/beta.txt").unwrap_or_default();
    println!("cargo::rustc-env=FIXTURE_BETA_LEN={}", body.len());
}
