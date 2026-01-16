
fn main() {
    // Missing rule: the script reads an environment variable and silently
    // ignores the fact that setting it would change the output.
    let v = std::env::var("OBVERSE_FIXTURE_ABSENT").unwrap_or_default();
    println!("cargo::rustc-env=FIXTURE_ENV_LEN={}", v.len());
}
