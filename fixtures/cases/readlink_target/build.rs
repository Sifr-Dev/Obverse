
fn main() {
    println!("cargo::rerun-if-changed=data/link.txt");
    // Two separate observations: where the link points, and the content the
    // link resolves to. A readlink alone never opens the target.
    let target = std::fs::read_link("data/link.txt").unwrap_or_default();
    let _ = std::fs::read_to_string("data/link.txt");
    println!("cargo::rustc-env=FIXTURE_TARGET={}", target.display());
}
