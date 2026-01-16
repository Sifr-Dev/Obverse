
fn main() {
    println!("cargo::rerun-if-changed=data/child.txt");
    // The read happens in a child process, not in the build script itself.
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg("cat data/child.txt")
        .output()
        .expect("spawn sh");
    println!("cargo::rustc-env=FIXTURE_LEN={}", out.stdout.len());
}
