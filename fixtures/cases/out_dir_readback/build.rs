
fn main() {
    let out = std::env::var("OUT_DIR").unwrap();
    let path = std::path::Path::new(&out).join("generated.rs");
    std::fs::write(&path, "pub const X: u8 = 1;\n").unwrap();
    // Reading our own output back is not an input dependency.
    let _ = std::fs::read_to_string(&path);
    let _ = std::fs::read_dir(&out);
    println!("cargo::rustc-env=FIXTURE_OUT=1");
}
