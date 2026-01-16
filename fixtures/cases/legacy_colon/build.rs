
fn main() {
    println!("cargo:rerun-if-changed=data/input.txt");
    println!("cargo:rerun-if-env-changed=OBVERSE_FIXTURE_PRESENT");
    let _ = std::fs::read_to_string("data/input.txt");
    let _ = std::env::var("OBVERSE_FIXTURE_PRESENT");
}
