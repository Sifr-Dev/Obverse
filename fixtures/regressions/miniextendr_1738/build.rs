
fn main() {
    // The environment gate is printed before any work, exactly like the
    // upstream script. The file rules are only printed after a successful
    // parse, so the error path has no file dependency.
    println!("cargo::rerun-if-env-changed=MINIEXTENDR_LINT");
    let source = std::fs::read_to_string("src/broken.rs").unwrap_or_default();
    if source.contains("obverse-unparseable") {
        println!("cargo::warning=miniextendr model: failed to parse src/broken.rs");
        std::process::exit(1);
    }
    println!("cargo::rerun-if-changed=src/broken.rs");
}
