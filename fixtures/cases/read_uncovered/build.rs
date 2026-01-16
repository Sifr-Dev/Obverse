
fn main() {
    // Reads a file without declaring it: the canonical broken contract.
    let _ = std::fs::read_to_string("data/input.txt");
    println!("cargo::rustc-env=FIXTURE=1");
}
