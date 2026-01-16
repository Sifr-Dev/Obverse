
fn main() {
    println!("cargo::rerun-if-changed=data/deep.txt");
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg("sh -c 'cat data/deep.txt'")
        .output()
        .expect("spawn sh");
    println!("cargo::rustc-env=FIXTURE_LEN={}", out.stdout.len());
}
