
fn main() {
    println!("cargo::rerun-if-changed=data/good.txt");
    let _ = std::fs::read_to_string("data/good.txt");
}
