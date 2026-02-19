
fn main() {
    // The environment gate is printed before any work, exactly like the
    // upstream script. The file rule is only printed after a successful parse,
    // so a source the script cannot parse leaves the rule set with the env gate
    // alone, while src/broken.rs has already been read. The crate then fails to
    // compile against the output the script never wrote.
    println!("cargo::rerun-if-env-changed=MINIEXTENDR_LINT");
    let source = std::fs::read_to_string("src/broken.rs").unwrap_or_default();
    if source.contains("obverse-unparseable") {
        println!("cargo::warning=miniextendr model: failed to parse src/broken.rs");
        return;
    }
    println!("cargo::rerun-if-changed=src/broken.rs");
    let out = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("generated.rs");
    std::fs::write(out, "pub const PARSED: u8 = 1;\n").unwrap();
}
