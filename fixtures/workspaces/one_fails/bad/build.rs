
fn main() {
    let _ = std::fs::read_to_string("data/bad.txt");
    std::process::exit(7);
}
