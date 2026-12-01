
fn main() {
    for name in ["a", "b", "c"] {
        println!("cargo::rerun-if-changed=data/{name}.txt");
    }
    let mut total = 0;
    for name in ["a", "b", "c"] {
        total += std::fs::read_to_string(format!("data/{name}.txt"))
            .map(|s| s.len())
            .unwrap_or(0);
    }
    println!("cargo::rustc-env=FIXTURE_TOTAL={total}");
}
