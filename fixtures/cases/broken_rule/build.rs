
fn main() {
    println!("cargo::rerun-if-changed=data/does-not-exist.txt");
    println!("cargo::rustc-env=FIXTURE=1");
}
