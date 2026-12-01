
fn main() {
    let is_dir = std::path::Path::new("data").is_dir();
    let is_file = std::path::Path::new("data/input.txt").is_file();
    println!("cargo::rustc-env=FIXTURE_DIR={is_dir}");
    println!("cargo::rustc-env=FIXTURE_FILE={is_file}");
}
