
fn main() {
    println!("cargo::rerun-if-env-changed=OBVERSE_FIXTURE_PRESENT");
    // The lookup happens in a child shell, not in the build script.
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg("printf %s \"$OBVERSE_FIXTURE_PRESENT\"")
        .output()
        .expect("spawn sh");
    println!("cargo::rustc-env=FIXTURE_HELPER_LEN={}", out.stdout.len());
}
