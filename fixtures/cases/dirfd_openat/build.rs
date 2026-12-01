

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

fn main() {
    println!("cargo::rerun-if-changed=assets");
    let dir = open_dir("assets");
    let body = read_fd(open_at(dir, "nested.txt"));
    let _ = stat_at(dir, "missing.txt");
    println!("cargo::rustc-env=FIXTURE_LEN={}", body.trim().len());
}
