
fn main() {
    // Copied in shape from Floresta #1519: Cargo resolves this relative to
    // `bin/florestad`, so it names `bin/.git/HEAD` (missing), not the
    // repository's `.git/HEAD`.
    println!("cargo::rerun-if-changed=../.git/HEAD");
    println!("cargo::rustc-env=FLORESTA_MODEL=1");
}
