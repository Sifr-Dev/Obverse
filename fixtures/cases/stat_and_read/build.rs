
fn main() {
    println!("cargo::rerun-if-changed=data/input.txt");
    let meta = std::fs::metadata("data/input.txt");
    println!("cargo::rustc-env=FIXTURE_SIZE={}", meta.map(|m| m.len()).unwrap_or(0));
    let _ = std::fs::read_to_string("data/input.txt");
}
