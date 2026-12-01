
fn main() {
    println!("cargo::rerun-if-changed=data/large.bin");
    let bytes = std::fs::read("data/large.bin").unwrap_or_default();
    println!("cargo::rustc-env=FIXTURE_LEN={}", bytes.len());
}
