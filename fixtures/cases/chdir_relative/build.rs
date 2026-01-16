
fn main() {
    std::env::set_current_dir("sub").unwrap();
    println!("cargo::rerun-if-changed=inside.txt");
    let _ = std::fs::read_to_string("inside.txt");
}
