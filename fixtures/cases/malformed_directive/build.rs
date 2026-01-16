
fn main() {
    println!("cargo::rerun-if-changed");
    println!("cargo::rerun-if-changed=");
    println!("cargo::rerun-if-env-changed=");
    println!("cargo::rustc-env=FIXTURE=1");
}
