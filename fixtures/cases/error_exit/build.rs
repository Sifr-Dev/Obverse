
fn main() {
    // Fails after reading an input: the error path still has a contract.
    let _ = std::fs::read_to_string("data/needed.txt");
    eprintln!("fixture: failing on purpose");
    std::process::exit(1);
}
