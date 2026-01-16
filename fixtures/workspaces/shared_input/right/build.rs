
fn main() {
    // Both members read the same shared file outside their own directory.
    println!("cargo::rerun-if-changed=../shared.txt");
    let body = std::fs::read_to_string("../shared.txt").unwrap_or_default();
    println!("cargo::rustc-env=FIXTURE_RIGHT_LEN={}", body.len());
}
