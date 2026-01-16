
fn main() {
    // include_str! is resolved by rustc at compile time, not by this process.
    // Obverse cannot see it and must not pretend otherwise.
    let embedded: &str = include_str!("data/embedded.txt");
    println!("cargo::rustc-env=FIXTURE_EMBEDDED_LEN={}", embedded.len());
}
