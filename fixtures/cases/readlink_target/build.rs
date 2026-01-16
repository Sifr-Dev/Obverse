
fn main() {
    println!("cargo::rerun-if-changed=data/link.txt");
    let target = std::fs::read_link("data/link.txt").unwrap_or_default();
    println!("cargo::rustc-env=FIXTURE_TARGET={}", target.display());
}
