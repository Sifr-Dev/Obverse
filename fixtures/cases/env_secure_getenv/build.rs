
type Cc = std::os::raw::c_char;
extern "C" {
    fn secure_getenv(name: *const Cc) -> *mut Cc;
}
fn main() {
    let name = std::ffi::CString::new("OBVERSE_FIXTURE_PRESENT").unwrap();
    let p = unsafe { secure_getenv(name.as_ptr()) };
    println!("cargo::rustc-env=FIXTURE_SECURE={}", !p.is_null());
}
