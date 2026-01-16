
fn main() {
    // Several short-lived children: exercises clone/exec attribution.
    for _ in 0..5 {
        let _ = std::process::Command::new("true").status();
    }
    println!("cargo::rustc-env=FIXTURE=1");
}
