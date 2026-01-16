
fn main() {
    let n = std::fs::read_dir("assets").map(|d| d.count()).unwrap_or(0);
    println!("cargo::rustc-env=FIXTURE_COUNT={n}");
}
