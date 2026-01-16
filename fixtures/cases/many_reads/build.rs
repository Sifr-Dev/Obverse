
fn main() {
    let mut total = 0;
    for i in 0..50 {
        let p = format!("data/f{i:02}.txt");
        println!("cargo::rerun-if-changed={p}");
        total += std::fs::read_to_string(&p).map(|s| s.len()).unwrap_or(0);
    }
    println!("cargo::rustc-env=FIXTURE_TOTAL={total}");
}
