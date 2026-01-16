
fn main() {
    println!("cargo::rerun-if-changed=data/input.txt");
    let body = std::fs::read_to_string("data/input.txt").unwrap_or_default();
    println!("cargo::rustc-env=FIXTURE_BODY_LEN={}", body.len());
}
