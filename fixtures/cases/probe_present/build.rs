
fn main() {
    println!("cargo::rerun-if-changed=data/present.flag");
    let flag = std::path::Path::new("data/present.flag").exists();
    println!("cargo::rustc-env=FIXTURE_FLAG={flag}");
}
