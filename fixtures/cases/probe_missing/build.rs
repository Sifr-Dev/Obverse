
fn main() {
    // Existence probe of a path that does not exist. Creating it later can
    // change the output, so the absence is itself a dependency.
    let flag = std::path::Path::new("data/optional.flag").exists();
    println!("cargo::rustc-env=FIXTURE_FLAG={flag}");
}
