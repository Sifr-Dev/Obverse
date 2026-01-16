
fn main() {
    println!("cargo::rerun-if-changed=data/ünïcode-文件.txt");
    let s = std::fs::read_to_string("data/ünïcode-文件.txt").unwrap_or_default();
    println!("cargo::rustc-env=FIXTURE_LEN={}", s.len());
}
