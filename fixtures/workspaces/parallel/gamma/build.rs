
fn main() {
    // Each package reads exactly one file, its own. A correct attribution
    // model reports zero cross-package observations.
    println!("cargo::rerun-if-changed=data/gamma.txt");
    let body = std::fs::read_to_string("data/gamma.txt").unwrap_or_default();
    println!("cargo::rustc-env=FIXTURE_GAMMA_LEN={}", body.len());
}
