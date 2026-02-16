
fn main() {
    println!("cargo::rerun-if-env-changed=OBVERSE_FIXTURE_PRESENT");
    // The lookup happens in a helper process, not in the build script. A shell
    // expands `$NAME` from its own copy of the environment and never calls
    // getenv, so the helper is this binary copied under its own name: it is a
    // real descendant that really calls getenv.
    if std::env::args().nth(1).as_deref() == Some("child") {
        let v = std::env::var("OBVERSE_FIXTURE_PRESENT").unwrap_or_default();
        print!("{v}");
        return;
    }
    let helper = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("helper");
    std::fs::copy(std::env::current_exe().unwrap(), &helper).unwrap();
    let out = std::process::Command::new(&helper)
        .arg("child")
        .output()
        .expect("spawn helper");
    println!("cargo::rustc-env=FIXTURE_HELPER_LEN={}", out.stdout.len());
}
