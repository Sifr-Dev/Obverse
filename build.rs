//! Compiles the LD_PRELOAD environment shim as a standalone `.so`.
//!
//! The shim is a real shared object, not a Rust crate, because it has to run
//! inside arbitrary build scripts without pulling in a Rust runtime and
//! without allocating. It is compiled here and embedded into the `obverse`
//! binary with `include_bytes!`, then written to a cache directory at run
//! time. That keeps deployment to a single file.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let src = manifest_dir.join("shim").join("envshim.c");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let target = out_dir.join("libobverse_envshim.so");

    println!("cargo:rerun-if-changed={}", src.display());
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CC");
    println!("cargo:rustc-env=OBVERSE_SHIM_EMBEDDED=1");

    let compiler = env::var("CC").unwrap_or_else(|_| "cc".to_string());

    // Never link the C object into the binary: it must stay a separate DSO so
    // LD_PRELOAD can interpose getenv().
    let mut cmd = Command::new(&compiler);
    cmd.arg("-O2")
        .arg("-fPIC")
        .arg("-shared")
        .arg("-Wall")
        .arg("-Wextra")
        .arg("-Wno-unused-parameter")
        .arg("-fvisibility=hidden")
        .arg("-D_GNU_SOURCE")
        .arg("-Wl,-soname,libobverse_envshim.so")
        .arg("-Wl,-z,now")
        .arg("-o")
        .arg(&target)
        .arg(&src)
        .arg("-ldl");

    match cmd.output() {
        Ok(out) if out.status.success() => {
            println!("cargo:warning=built environment shim {}", target.display());
        }
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            // A missing C compiler must not make the whole tool unbuildable:
            // the environment observation layer is explicitly optional and
            // reports itself as unavailable when absent.
            println!(
                "cargo:warning=could not build the LD_PRELOAD environment shim with `{}`; \
                 `obverse trace` will report env coverage as unavailable. Compiler said: {}",
                compiler,
                stderr.lines().next().unwrap_or("<no output>")
            );
            // Create a zero-length marker so include_bytes! still resolves.
            std::fs::write(&target, b"").expect("write shim placeholder");
        }
        Err(err) => {
            println!(
                "cargo:warning=could not run `{}` to build the environment shim ({}); \
                 env coverage will be reported as unavailable",
                compiler, err
            );
            std::fs::write(&target, b"").expect("write shim placeholder");
        }
    }

    println!(
        "cargo:rustc-env=OBVERSE_SHIM_PATH={}",
        Path::new(&target).display()
    );
}
