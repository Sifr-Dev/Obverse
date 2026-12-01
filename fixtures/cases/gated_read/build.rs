
fn main() {
    println!("cargo::rerun-if-env-changed=OBVERSE_FIXTURE_PRESENT");
    println!("cargo::rerun-if-changed=data/always.txt");
    let _ = std::fs::read_to_string("data/always.txt");
    if std::env::var("OBVERSE_FIXTURE_PRESENT").is_ok() {
        // Only read when the gate is open: the input is feature-dependent.
        let _ = std::fs::read_to_string("data/gated.txt");
    }
}
