
fn main() {
    println!("cargo::rerun-if-changed=data/a/b/c/d/e/leaf.txt");
    let _ = std::fs::read_to_string("data/a/b/c/d/e/leaf.txt");
}
