#!/usr/bin/env python3
"""Generate the fixture crates. Kept in-tree so the layout is reproducible.

Every fixture is a dependency-free Cargo package (no network needed) whose
build script exercises one specific observable behaviour.
"""

import os
import pathlib
import shutil
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
CASES = ROOT / "fixtures" / "cases"
WS = ROOT / "fixtures" / "workspaces"


def write(path: pathlib.Path, text: str):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)


def manifest(name: str, extra: str = "") -> str:
    return f"""[package]
name = "{name}"
version = "0.1.0"
edition = "2021"
build = "build.rs"
{extra}
[dependencies]
"""


def case(name: str, build_rs: str, files: dict, extra: str = ""):
    d = CASES / name
    write(d / "Cargo.toml", manifest(name.replace("_", "-"), extra))
    write(d / "build.rs", build_rs)
    write(d / "src" / "lib.rs", "// fixture crate\n")
    for rel, content in files.items():
        write(d / rel, content)


SYSCALL_HELPERS = r'''
// Minimal syscall shims: fixtures must not depend on external crates, and
// these let a build script exercise genuine dirfd-relative syscalls.
type Cc = std::os::raw::c_char;
extern "C" {
    fn syscall(num: std::os::raw::c_long, ...) -> std::os::raw::c_long;
}
const SYS_OPEN: std::os::raw::c_long = 2;
const SYS_OPENAT: std::os::raw::c_long = 257;
const SYS_NEWFSTATAT: std::os::raw::c_long = 262;
const AT_FDCWD: std::os::raw::c_long = -100;
const O_RDONLY: std::os::raw::c_long = 0;
const O_DIRECTORY: std::os::raw::c_long = 0o200000;
const O_CLOEXEC: std::os::raw::c_long = 0o2000000;

fn cstr(s: &str) -> std::ffi::CString {
    std::ffi::CString::new(s).unwrap()
}

fn open_dir(path: &str) -> i64 {
    let p = cstr(path);
    unsafe {
        syscall(
            SYS_OPEN,
            p.as_ptr() as *const Cc,
            O_RDONLY | O_DIRECTORY | O_CLOEXEC,
        ) as i64
    }
}

fn open_at(dirfd: i64, name: &str) -> i64 {
    let p = cstr(name);
    unsafe {
        syscall(
            SYS_OPENAT,
            dirfd,
            p.as_ptr() as *const Cc,
            O_RDONLY | O_CLOEXEC,
        ) as i64
    }
}

fn stat_at(dirfd: i64, name: &str) -> i64 {
    let p = cstr(name);
    let mut buf = [0u8; 144];
    unsafe {
        syscall(
            SYS_NEWFSTATAT,
            dirfd,
            p.as_ptr() as *const Cc,
            buf.as_mut_ptr(),
            0,
        ) as i64
    }
}

fn read_fd(fd: i64) -> String {
    use std::io::Read;
    use std::os::unix::io::FromRawFd;
    if fd < 0 {
        return String::new();
    }
    let mut file = unsafe { std::fs::File::from_raw_fd(fd as i32) };
    let mut s = String::new();
    let _ = file.read_to_string(&mut s);
    s
}
'''

# --- simple single-input cases --------------------------------------------
case(
    "read_one",
    r'''
fn main() {
    println!("cargo::rerun-if-changed=data/input.txt");
    let body = std::fs::read_to_string("data/input.txt").unwrap_or_default();
    println!("cargo::rustc-env=FIXTURE_BODY_LEN={}", body.len());
}
''',
    {"data/input.txt": "hello\n"},
)

case(
    "read_uncovered",
    r'''
fn main() {
    // Reads a file without declaring it: the canonical broken contract.
    let _ = std::fs::read_to_string("data/input.txt");
    println!("cargo::rustc-env=FIXTURE=1");
}
''',
    {"data/input.txt": "hello\n"},
)

case(
    "probe_missing",
    r'''
fn main() {
    // Existence probe of a path that does not exist. Creating it later can
    // change the output, so the absence is itself a dependency.
    let flag = std::path::Path::new("data/optional.flag").exists();
    println!("cargo::rustc-env=FIXTURE_FLAG={flag}");
}
''',
    {"data/input.txt": "x\n"},
)

case(
    "probe_present",
    r'''
fn main() {
    println!("cargo::rerun-if-changed=data/present.flag");
    let flag = std::path::Path::new("data/present.flag").exists();
    println!("cargo::rustc-env=FIXTURE_FLAG={flag}");
}
''',
    {"data/present.flag": "yes\n"},
)

case(
    "dir_enumerate",
    r'''
fn main() {
    println!("cargo::rerun-if-changed=assets");
    let mut names: Vec<String> = std::fs::read_dir("assets")
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    names.sort();
    println!("cargo::rustc-env=FIXTURE_ASSETS={}", names.join(","));
}
''',
    {"assets/a.txt": "a\n", "assets/b.txt": "b\n", "assets/c.txt": "c\n"},
)

case(
    "dir_enumerate_uncovered",
    r'''
fn main() {
    let n = std::fs::read_dir("assets").map(|d| d.count()).unwrap_or(0);
    println!("cargo::rustc-env=FIXTURE_COUNT={n}");
}
''',
    {"assets/a.txt": "a\n", "assets/b.txt": "b\n"},
)

case(
    "symlink_file",
    r'''
fn main() {
    println!("cargo::rerun-if-changed=data/link.txt");
    let body = std::fs::read_to_string("data/link.txt").unwrap_or_default();
    println!("cargo::rustc-env=FIXTURE_LEN={}", body.len());
}
''',
    {"data/target.txt": "symlink-target\n"},
)

case(
    "readlink_target",
    r'''
fn main() {
    println!("cargo::rerun-if-changed=data/link.txt");
    // Two separate observations: where the link points, and the content the
    // link resolves to. A readlink alone never opens the target.
    let target = std::fs::read_link("data/link.txt").unwrap_or_default();
    let _ = std::fs::read_to_string("data/link.txt");
    println!("cargo::rustc-env=FIXTURE_TARGET={}", target.display());
}
''',
    {"data/target.txt": "x\n"},
)

case(
    "symlink_dir",
    r'''
fn main() {
    println!("cargo::rerun-if-changed=linked");
    let body = std::fs::read_to_string("linked/inner.txt").unwrap_or_default();
    println!("cargo::rustc-env=FIXTURE_LEN={}", body.len());
}
''',
    {"real/inner.txt": "through-a-directory-symlink\n"},
)

case(
    "dirfd_openat",
    r'''
''' + SYSCALL_HELPERS + r'''
fn main() {
    println!("cargo::rerun-if-changed=assets");
    let dir = open_dir("assets");
    let body = read_fd(open_at(dir, "nested.txt"));
    let _ = stat_at(dir, "missing.txt");
    println!("cargo::rustc-env=FIXTURE_LEN={}", body.trim().len());
}
''',
    {"assets/nested.txt": "dirfd-relative\n"},
)

case(
    "child_helper",
    r'''
fn main() {
    println!("cargo::rerun-if-changed=data/child.txt");
    // The read happens in a child process, not in the build script itself.
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg("cat data/child.txt")
        .output()
        .expect("spawn sh");
    println!("cargo::rustc-env=FIXTURE_LEN={}", out.stdout.len());
}
''',
    {"data/child.txt": "read-by-a-child\n"},
)

case(
    "nested_grandchild",
    r'''
fn main() {
    println!("cargo::rerun-if-changed=data/deep.txt");
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg("sh -c 'cat data/deep.txt'")
        .output()
        .expect("spawn sh");
    println!("cargo::rustc-env=FIXTURE_LEN={}", out.stdout.len());
}
''',
    {"data/deep.txt": "read-by-a-grandchild\n"},
)

case(
    "env_present",
    r'''
fn main() {
    println!("cargo::rerun-if-env-changed=OBVERSE_FIXTURE_PRESENT");
    let v = std::env::var("OBVERSE_FIXTURE_PRESENT").unwrap_or_default();
    println!("cargo::rustc-env=FIXTURE_ENV_LEN={}", v.len());
}
''',
    {},
)

case(
    "env_absent",
    r'''
fn main() {
    // Missing rule: the script reads an environment variable and silently
    // ignores the fact that setting it would change the output.
    let v = std::env::var("OBVERSE_FIXTURE_ABSENT").unwrap_or_default();
    println!("cargo::rustc-env=FIXTURE_ENV_LEN={}", v.len());
}
''',
    {},
)

case(
    "env_secret",
    r'''
fn main() {
    // The value must never reach a report; only the name may.
    println!("cargo::rerun-if-env-changed=OBVERSE_TEST_SECRET_TOKEN");
    let v = std::env::var("OBVERSE_TEST_SECRET_TOKEN").unwrap_or_default();
    println!("cargo::rustc-env=FIXTURE_SECRET_LEN={}", v.len());
}
''',
    {},
)

case(
    "env_secure_getenv",
    r'''
type Cc = std::os::raw::c_char;
extern "C" {
    fn secure_getenv(name: *const Cc) -> *mut Cc;
}
fn main() {
    let name = std::ffi::CString::new("OBVERSE_FIXTURE_PRESENT").unwrap();
    let p = unsafe { secure_getenv(name.as_ptr()) };
    println!("cargo::rustc-env=FIXTURE_SECURE={}", !p.is_null());
}
''',
    {},
)

case(
    "error_exit",
    r'''
fn main() {
    // Fails after reading an input: the error path still has a contract.
    let _ = std::fs::read_to_string("data/needed.txt");
    eprintln!("fixture: failing on purpose");
    std::process::exit(1);
}
''',
    {"data/needed.txt": "needed\n"},
)

case(
    "error_before_emit",
    r'''
fn main() {
    eprintln!("fixture: failing immediately");
    std::process::exit(3);
}
''',
    {},
)

case(
    "perfect_contract",
    r'''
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
''',
    {"data/a.txt": "a\n", "data/b.txt": "bb\n", "data/c.txt": "ccc\n"},
)

case(
    "excess_rule",
    r'''
fn main() {
    println!("cargo::rerun-if-changed=data/read.txt");
    // Declared but never read: over-declaration is still a contract error,
    // because it forces needless rebuilds.
    println!("cargo::rerun-if-changed=data/never-read.txt");
    let _ = std::fs::read_to_string("data/read.txt");
}
''',
    {"data/read.txt": "x\n", "data/never-read.txt": "y\n"},
)

case(
    "broken_rule",
    r'''
fn main() {
    println!("cargo::rerun-if-changed=data/does-not-exist.txt");
    println!("cargo::rustc-env=FIXTURE=1");
}
''',
    {},
)

case(
    "malformed_directive",
    r'''
fn main() {
    println!("cargo::rerun-if-changed");
    println!("cargo::rerun-if-changed=");
    println!("cargo::rerun-if-env-changed=");
    println!("cargo::rustc-env=FIXTURE=1");
}
''',
    {},
)

case(
    "legacy_colon",
    r'''
fn main() {
    println!("cargo:rerun-if-changed=data/input.txt");
    println!("cargo:rerun-if-env-changed=OBVERSE_FIXTURE_PRESENT");
    let _ = std::fs::read_to_string("data/input.txt");
    let _ = std::env::var("OBVERSE_FIXTURE_PRESENT");
}
''',
    {"data/input.txt": "legacy\n"},
)

case(
    "include_str",
    r'''
fn main() {
    // include_str! is resolved by rustc at compile time, not by this process.
    // Obverse cannot see it and must not pretend otherwise.
    let embedded: &str = include_str!("data/embedded.txt");
    println!("cargo::rustc-env=FIXTURE_EMBEDDED_LEN={}", embedded.len());
}
''',
    {"data/embedded.txt": "compiled-in\n"},
)

case(
    "out_dir_readback",
    r'''
fn main() {
    let out = std::env::var("OUT_DIR").unwrap();
    let path = std::path::Path::new(&out).join("generated.rs");
    std::fs::write(&path, "pub const X: u8 = 1;\n").unwrap();
    // Reading our own output back is not an input dependency.
    let _ = std::fs::read_to_string(&path);
    let _ = std::fs::read_dir(&out);
    println!("cargo::rustc-env=FIXTURE_OUT=1");
}
''',
    {},
)

case(
    "chdir_relative",
    r'''
fn main() {
    std::env::set_current_dir("sub").unwrap();
    println!("cargo::rerun-if-changed=inside.txt");
    let _ = std::fs::read_to_string("inside.txt");
}
''',
    {"sub/inside.txt": "relative-to-a-changed-cwd\n"},
)

case(
    "many_reads",
    r'''
fn main() {
    let mut total = 0;
    for i in 0..50 {
        let p = format!("data/f{i:02}.txt");
        println!("cargo::rerun-if-changed={p}");
        total += std::fs::read_to_string(&p).map(|s| s.len()).unwrap_or(0);
    }
    println!("cargo::rustc-env=FIXTURE_TOTAL={total}");
}
''',
    {f"data/f{i:02}.txt": f"{i}\n" for i in range(50)},
)

case(
    "unicode_path",
    r'''
fn main() {
    println!("cargo::rerun-if-changed=data/ünïcode-文件.txt");
    let s = std::fs::read_to_string("data/ünïcode-文件.txt").unwrap_or_default();
    println!("cargo::rustc-env=FIXTURE_LEN={}", s.len());
}
''',
    {"data/ünïcode-文件.txt": "unicode\n"},
)

case(
    "deep_path",
    r'''
fn main() {
    println!("cargo::rerun-if-changed=data/a/b/c/d/e/leaf.txt");
    let _ = std::fs::read_to_string("data/a/b/c/d/e/leaf.txt");
}
''',
    {"data/a/b/c/d/e/leaf.txt": "deep\n"},
)

case(
    "large_read",
    r'''
fn main() {
    println!("cargo::rerun-if-changed=data/large.bin");
    let bytes = std::fs::read("data/large.bin").unwrap_or_default();
    println!("cargo::rustc-env=FIXTURE_LEN={}", bytes.len());
}
''',
    {"data/large.bin": ("0123456789abcdef" * 16384)},
)

case(
    "helper_env",
    r'''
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
''',
    {},
)

case(
    "walk_dir",
    r'''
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
''',
    {
        "tree/a.txt": "a\n",
        "tree/one/b.txt": "b\n",
        "tree/one/two/c.txt": "c\n",
        "tree/one/two/three/d.txt": "d\n",
    },
)

case(
    "canonicalize_path",
    r'''
fn main() {
    let canonical = std::fs::canonicalize("data").unwrap_or_default();
    println!("cargo::rustc-env=FIXTURE_CANON={}", canonical.display());
}
''',
    {"data/x.txt": "x\n"},
)

case(
    "spawn_trues",
    r'''
fn main() {
    // Several short-lived children: exercises clone/exec attribution.
    for _ in 0..5 {
        let _ = std::process::Command::new("true").status();
    }
    println!("cargo::rustc-env=FIXTURE=1");
}
''',
    {},
)

case(
    "probe_dir",
    r'''
fn main() {
    let is_dir = std::path::Path::new("data").is_dir();
    let is_file = std::path::Path::new("data/input.txt").is_file();
    println!("cargo::rustc-env=FIXTURE_DIR={is_dir}");
    println!("cargo::rustc-env=FIXTURE_FILE={is_file}");
}
''',
    {"data/input.txt": "x\n"},
)

case(
    "stat_and_read",
    r'''
fn main() {
    println!("cargo::rerun-if-changed=data/input.txt");
    let meta = std::fs::metadata("data/input.txt");
    println!("cargo::rustc-env=FIXTURE_SIZE={}", meta.map(|m| m.len()).unwrap_or(0));
    let _ = std::fs::read_to_string("data/input.txt");
}
''',
    {"data/input.txt": "stat-and-read\n"},
)

case(
    "two_env",
    r'''
fn main() {
    println!("cargo::rerun-if-env-changed=OBVERSE_FIXTURE_PRESENT");
    println!("cargo::rerun-if-env-changed=OBVERSE_FIXTURE_UNSET");
    let a = std::env::var("OBVERSE_FIXTURE_PRESENT").is_ok();
    let b = std::env::var("OBVERSE_FIXTURE_UNSET").is_ok();
    println!("cargo::rustc-env=FIXTURE_PAIR={a}{b}");
}
''',
    {},
)

case(
    "gated_read",
    r'''
fn main() {
    println!("cargo::rerun-if-env-changed=OBVERSE_FIXTURE_PRESENT");
    println!("cargo::rerun-if-changed=data/always.txt");
    let _ = std::fs::read_to_string("data/always.txt");
    if std::env::var("OBVERSE_FIXTURE_PRESENT").is_ok() {
        // Only read when the gate is open: the input is feature-dependent.
        let _ = std::fs::read_to_string("data/gated.txt");
    }
}
''',
    {"data/always.txt": "a\n", "data/gated.txt": "g\n"},
)

case(
    "no_build_script_reads",
    r'''
fn main() {
    println!("cargo::rustc-env=FIXTURE=1");
}
''',
    {},
)

# --- workspaces ------------------------------------------------------------
def workspace(name: str, members: list, shared_files: dict = None):
    d = WS / name
    write(
        d / "Cargo.toml",
        "[workspace]\nresolver = \"2\"\nmembers = ["
        + ", ".join(f'"{m}"' for m in members)
        + "]\n",
    )
    for (member_name, build_rs, files) in members:
        pass
    return d


def member(ws_dir: pathlib.Path, name: str, build_rs: str, files: dict, extra: str = ""):
    d = ws_dir / name
    write(d / "Cargo.toml", manifest(name.replace("_", "-"), extra))
    write(d / "build.rs", build_rs)
    write(d / "src" / "lib.rs", "// fixture member\n")
    for rel, content in files.items():
        write(d / rel, content)


parallel = WS / "parallel"
write(
    parallel / "Cargo.toml",
    "[workspace]\nresolver = \"2\"\nmembers = [\"alpha\", \"beta\", \"gamma\"]\n",
)
for idx, name in enumerate(["alpha", "beta", "gamma"]):
    member(
        parallel,
        name,
        f'''
fn main() {{
    // Each package reads exactly one file, its own. A correct attribution
    // model reports zero cross-package observations.
    println!("cargo::rerun-if-changed=data/{name}.txt");
    let body = std::fs::read_to_string("data/{name}.txt").unwrap_or_default();
    println!("cargo::rustc-env=FIXTURE_{name.upper()}_LEN={{}}", body.len());
}}
''',
        {f"data/{name}.txt": f"{name}-payload\n"},
    )

shared = WS / "shared_input"
write(
    shared / "Cargo.toml",
    "[workspace]\nresolver = \"2\"\nmembers = [\"left\", \"right\"]\n",
)
for name in ["left", "right"]:
    member(
        shared,
        name,
        f'''
fn main() {{
    // Both members read the same shared file outside their own directory.
    println!("cargo::rerun-if-changed=../shared.txt");
    let body = std::fs::read_to_string("../shared.txt").unwrap_or_default();
    println!("cargo::rustc-env=FIXTURE_{name.upper()}_LEN={{}}", body.len());
}}
''',
        {},
    )
write(shared / "shared.txt", "shared-between-packages\n")

failing = WS / "one_fails"
write(
    failing / "Cargo.toml",
    "[workspace]\nresolver = \"2\"\nmembers = [\"good\", \"bad\"]\n",
)
member(
    failing,
    "good",
    r'''
fn main() {
    println!("cargo::rerun-if-changed=data/good.txt");
    let _ = std::fs::read_to_string("data/good.txt");
}
''',
    {"data/good.txt": "good\n"},
)
member(
    failing,
    "bad",
    r'''
fn main() {
    let _ = std::fs::read_to_string("data/bad.txt");
    std::process::exit(7);
}
''',
    {"data/bad.txt": "bad\n"},
)

# Symlinks cannot be created with write_text and must be relative so the
# fixtures stay portable when the repository moves.
def link(path: pathlib.Path, target: str):
    path.parent.mkdir(parents=True, exist_ok=True)
    if path.is_symlink() or path.exists():
        path.unlink()
    os.symlink(target, path)

link(CASES / "symlink_file" / "data" / "link.txt", "target.txt")
link(CASES / "symlink_dir" / "linked", "real")
link(CASES / "readlink_target" / "data" / "link.txt", "target.txt")


# --- upstream-inspired local regressions ----------------------------------
# These are *local models* of the failure shapes described in public issues.
# They are not reproductions of the upstream repositories: the crates here are
# minimal and written from scratch. See docs/VERIFICATION.md.
REGR = ROOT / "fixtures" / "regressions"

# Floresta #1519: a directive that is correct for one directory points outside
# the package after the package moves down a level, so Cargo watches a path
# that does not exist and reruns forever.
floresta = REGR / "floresta_1519"
write(floresta / ".git" / "HEAD", "ref: refs/heads/main\n")
write(
    floresta / "bin" / "florestad" / "Cargo.toml",
    manifest("florestad") + "\n[workspace]\n",
)
write(
    floresta / "bin" / "florestad" / "build.rs",
    r'''
fn main() {
    // Copied in shape from Floresta #1519: Cargo resolves this relative to
    // `bin/florestad`, so it names `bin/.git/HEAD` (missing), not the
    // repository's `.git/HEAD`.
    println!("cargo::rerun-if-changed=../.git/HEAD");
    println!("cargo::rustc-env=FLORESTA_MODEL=1");
}
''',
)
write(floresta / "bin" / "florestad" / "src" / "lib.rs", "// regression model\n")

# miniextendr #1738: rerun-if-changed is emitted only on the success path, so
# a parse error leaves the build script with no file dependency at all and the
# stale warning is replayed until build.rs is touched.
miniext = REGR / "miniextendr_1738"
write(miniext / "Cargo.toml", manifest("miniextendr-lint-model") + "\n[workspace]\n")
write(
    miniext / "build.rs",
    r'''
fn main() {
    // The environment gate is printed before any work, exactly like the
    // upstream script. The file rule is only printed after a successful parse,
    // so a source the script cannot parse leaves the rule set with the env gate
    // alone, while src/broken.rs has already been read. The crate then fails to
    // compile against the output the script never wrote.
    println!("cargo::rerun-if-env-changed=MINIEXTENDR_LINT");
    let source = std::fs::read_to_string("src/broken.rs").unwrap_or_default();
    if source.contains("obverse-unparseable") {
        println!("cargo::warning=miniextendr model: failed to parse src/broken.rs");
        return;
    }
    println!("cargo::rerun-if-changed=src/broken.rs");
    let out = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("generated.rs");
    std::fs::write(out, "pub const PARSED: u8 = 1;\n").unwrap();
}
''',
)
write(
    miniext / "src" / "lib.rs",
    'include!(concat!(env!("OUT_DIR"), "/generated.rs"));\n',
)
write(miniext / "src" / "broken.rs", "// obverse-unparseable\n")


# --- mutation matrix -------------------------------------------------------
# 100 inputs that are declared and embedded in the output, and 100 that are
# read but never declared. `obverse verify` should classify the first 100 as
# rerun+changed and the second 100 as no-rerun, with no errors.
matrix = ROOT / "fixtures" / "matrix"
write(matrix / "Cargo.toml", manifest("obverse-matrix") + "\n[workspace]\n")
write(matrix / "src" / "lib.rs", "// mutation matrix fixture\n")
declared_lines = "\n".join(
    f'    println!("cargo::rerun-if-changed=data/declared/d{i:03}.txt");'
    for i in range(100)
)
write(
    matrix / "build.rs",
    f'''
// Generated by scripts/gen-fixtures.py.
fn main() {{
{declared_lines}
    let mut total = 0usize;
    for i in 0..100 {{
        let declared = std::fs::read_to_string(format!("data/declared/d{{i:03}}.txt"))
            .unwrap_or_default();
        let undeclared = std::fs::read_to_string(format!("data/neutral/n{{i:03}}.txt"))
            .unwrap_or_default();
        total += declared.len() + undeclared.len();
    }}
    println!("cargo::rustc-env=MATRIX_TOTAL={{total}}");
}}
''',
)
for i in range(100):
    write(matrix / "data" / "declared" / f"d{i:03}.txt", f"declared-{i:03}\n")
    write(matrix / "data" / "neutral" / f"n{i:03}.txt", f"neutral-{i:03}\n")

print("fixtures written")
