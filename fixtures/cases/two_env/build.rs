
fn main() {
    println!("cargo::rerun-if-env-changed=OBVERSE_FIXTURE_PRESENT");
    println!("cargo::rerun-if-env-changed=OBVERSE_FIXTURE_UNSET");
    let a = std::env::var("OBVERSE_FIXTURE_PRESENT").is_ok();
    let b = std::env::var("OBVERSE_FIXTURE_UNSET").is_ok();
    println!("cargo::rustc-env=FIXTURE_PAIR={a}{b}");
}
