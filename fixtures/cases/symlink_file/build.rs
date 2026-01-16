
fn main() {
    println!("cargo::rerun-if-changed=data/link.txt");
    let body = std::fs::read_to_string("data/link.txt").unwrap_or_default();
    println!("cargo::rustc-env=FIXTURE_LEN={}", body.len());
}
