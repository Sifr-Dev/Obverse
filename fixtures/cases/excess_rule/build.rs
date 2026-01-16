
fn main() {
    println!("cargo::rerun-if-changed=data/read.txt");
    // Declared but never read: over-declaration is still a contract error,
    // because it forces needless rebuilds.
    println!("cargo::rerun-if-changed=data/never-read.txt");
    let _ = std::fs::read_to_string("data/read.txt");
}
