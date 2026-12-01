
fn main() {
    println!("cargo::rerun-if-changed=assets");
    let mut names: Vec<String> = std::fs::read_dir("assets")
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    names.sort();
    println!("cargo::rustc-env=FIXTURE_ASSETS={}", names.join(","));
}
