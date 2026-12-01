
fn walk(dir: &std::path::Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, out);
        } else {
            out.push(path.to_string_lossy().into_owned());
            let _ = std::fs::read(&path);
        }
    }
}
fn main() {
    println!("cargo::rerun-if-changed=tree");
    let mut files = Vec::new();
    walk(std::path::Path::new("tree"), &mut files);
    files.sort();
    println!("cargo::rustc-env=FIXTURE_FILES={}", files.len());
}
