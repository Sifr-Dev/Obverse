
fn main() {
    println!("cargo::rerun-if-changed=linked");
    let body = std::fs::read_to_string("linked/inner.txt").unwrap_or_default();
    println!("cargo::rustc-env=FIXTURE_LEN={}", body.len());
}
