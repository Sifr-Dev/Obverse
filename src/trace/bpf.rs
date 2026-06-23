//! seccomp-BPF program generation.
//!
//! Tracing every syscall with `PTRACE_SYSCALL` costs two stops per system call
//! and turns a two-second build into a minute. Instead the traced child
//! installs a filter that returns `SECCOMP_RET_TRACE` *only* for the syscalls
//! this tool cares about, so the tracer wakes up just for file, directory,
//! exec and cwd activity. The filter is inherited by every descendant.
//!
//! When the filter cannot be installed (`no_new_privs` refused, seccomp
//! unavailable, foreign architecture) the supervisor falls back to full
//! syscall tracing and says so in the report; it never silently claims
//! coverage it does not have.

use std::os::raw::c_int;

pub const SECCOMP_SET_MODE_FILTER: u32 = 1;
pub const SECCOMP_FILTER_FLAG_TSYNC: u32 = 1;
pub const SECCOMP_RET_TRACE: u32 = 0x7ff0_0000;
pub const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;
pub const AUDIT_ARCH_X86_64: u32 = 0xC000_003E;

// --- x86_64 syscall numbers (hard-coded: the product boundary is Linux
// x86_64, and libc does not expose every constant we need).
pub const SYS_OPEN: i64 = 2;
pub const SYS_STAT: i64 = 4;
pub const SYS_LSTAT: i64 = 6;
pub const SYS_CREAT: i64 = 85;
pub const SYS_ACCESS: i64 = 21;
pub const SYS_TRUNCATE: i64 = 76;
pub const SYS_GETDENTS: i64 = 78;
pub const SYS_CHDIR: i64 = 80;
pub const SYS_FCHDIR: i64 = 81;
pub const SYS_RENAME: i64 = 82;
pub const SYS_MKDIR: i64 = 83;
pub const SYS_UNLINK: i64 = 87;
pub const SYS_READLINK: i64 = 89;
pub const SYS_GETDENTS64: i64 = 217;
pub const SYS_OPENAT: i64 = 257;
pub const SYS_MKDIRAT: i64 = 258;
pub const SYS_NEWFSTATAT: i64 = 262;
pub const SYS_UNLINKAT: i64 = 263;
pub const SYS_RENAMEAT: i64 = 264;
pub const SYS_READLINKAT: i64 = 267;
pub const SYS_FACCESSAT: i64 = 269;
pub const SYS_EXECVE: i64 = 59;
pub const SYS_EXECVEAT: i64 = 322;
pub const SYS_RENAMEAT2: i64 = 316;
pub const SYS_OPENAT2: i64 = 437;
pub const SYS_FACCESSAT2: i64 = 439;
/// glibc 2.33 and newer implement `stat`, `lstat` and `fstatat` on top of
/// `statx`, so a tracer that does not trap 332 sees no file metadata calls at
/// all on a current distribution.
pub const SYS_STATX: i64 = 332;

/// Syscalls the filter passes to the tracer.
///
/// `execve` and `execveat` are trapped for their path argument only. The
/// observation is completed at `PTRACE_O_TRACEEXEC` rather than at a syscall
/// exit, because a successful execve never produces one.
pub const TRACED_SYSCALLS: &[i64] = &[
    SYS_OPEN,
    SYS_STAT,
    SYS_LSTAT,
    SYS_CREAT,
    SYS_ACCESS,
    SYS_TRUNCATE,
    SYS_GETDENTS,
    SYS_CHDIR,
    SYS_FCHDIR,
    SYS_RENAME,
    SYS_MKDIR,
    SYS_UNLINK,
    SYS_READLINK,
    SYS_GETDENTS64,
    SYS_OPENAT,
    SYS_MKDIRAT,
    SYS_NEWFSTATAT,
    SYS_UNLINKAT,
    SYS_RENAMEAT,
    SYS_READLINKAT,
    SYS_FACCESSAT,
    SYS_STATX,
    SYS_EXECVE,
    SYS_EXECVEAT,
    SYS_RENAMEAT2,
    SYS_OPENAT2,
    SYS_FACCESSAT2,
];

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct SockFilter {
    pub code: u16,
    pub jt: u8,
    pub jf: u8,
    pub k: u32,
}

#[repr(C)]
pub struct SockFprog {
    pub len: u16,
    pub filter: *const SockFilter,
}

const BPF_LD: u16 = 0x00;
const BPF_W: u16 = 0x00;
const BPF_ABS: u16 = 0x20;
const BPF_JMP: u16 = 0x05;
const BPF_JEQ: u16 = 0x10;
const BPF_K: u16 = 0x00;
const BPF_RET: u16 = 0x06;

const CALL: u16 = BPF_JMP | BPF_JEQ | BPF_K; // 0x15
const LOAD_ABS: u16 = BPF_LD | BPF_W | BPF_ABS; // 0x20
const RET: u16 = BPF_RET | BPF_K; // 0x06

fn ld_arch() -> SockFilter {
    SockFilter {
        code: LOAD_ABS,
        jt: 0,
        jf: 0,
        k: 4, // offsetof(seccomp_data, arch)
    }
}

fn ld_nr() -> SockFilter {
    SockFilter {
        code: LOAD_ABS,
        jt: 0,
        jf: 0,
        k: 0, // offsetof(seccomp_data, nr)
    }
}

fn ret(action: u32) -> SockFilter {
    SockFilter {
        code: RET,
        jt: 0,
        jf: 0,
        k: action,
    }
}

fn jeq(value: u32, jt: u8, jf: u8) -> SockFilter {
    SockFilter {
        code: CALL,
        jt,
        jf,
        k: value,
    }
}

/// Build the filter: allow everything except the syscalls we want to see,
/// which are handed to the tracer. Unknown architectures are allowed through
/// rather than killed, because a foreign-arch child must not be broken by us.
pub fn build_filter() -> Vec<SockFilter> {
    let mut p = Vec::with_capacity(8 + TRACED_SYSCALLS.len() * 2);
    p.push(ld_arch());
    // If arch matches, skip the following ALLOW.
    p.push(jeq(AUDIT_ARCH_X86_64, 1, 0));
    p.push(ret(SECCOMP_RET_ALLOW));
    p.push(ld_nr());
    for nr in TRACED_SYSCALLS {
        p.push(jeq(*nr as u32, 0, 1)); // equal -> fall through, else skip RET
        p.push(ret(SECCOMP_RET_TRACE));
    }
    p.push(ret(SECCOMP_RET_ALLOW));
    p
}

pub fn arch_supported() -> bool {
    cfg!(target_arch = "x86_64")
}

/// Install the filter in the calling thread. Returns 0 on success or a
/// negative errno.
///
/// # Safety
/// Must be called in the forked child after `PTRACE_TRACEME`, before `execve`.
pub unsafe fn install_filter(program: &[SockFilter]) -> c_int {
    let mut prog = SockFprog {
        len: program.len() as u16,
        filter: program.as_ptr(),
    };
    let rc = libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
    if rc != 0 {
        return -unsafe { *libc::__errno_location() };
    }
    let rc = libc::syscall(
        libc::SYS_seccomp,
        SECCOMP_SET_MODE_FILTER as libc::c_ulong,
        SECCOMP_FILTER_FLAG_TSYNC as libc::c_ulong,
        &mut prog as *mut SockFprog,
    );
    if rc != 0 {
        return -unsafe { *libc::__errno_location() };
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_is_well_formed() {
        let p = build_filter();
        // All jumps stay inside the program.
        for (i, f) in p.iter().enumerate() {
            if f.code == CALL {
                assert!(i + 1 + f.jt as usize <= p.len(), "jt out of range at {i}");
                assert!(i + 1 + f.jf as usize <= p.len(), "jf out of range at {i}");
            }
        }
        assert_eq!(
            p[1].k, AUDIT_ARCH_X86_64,
            "architecture check must come first"
        );
        // Last instruction must be an allow.
        assert_eq!(p.last().unwrap().k, SECCOMP_RET_ALLOW);
        assert_eq!(p.len(), 4 + TRACED_SYSCALLS.len() * 2 + 1);
    }

    #[test]
    fn every_traced_syscall_returns_trace() {
        let p = build_filter();
        let mut traced = 0;
        for f in p.iter().filter(|f| f.code == CALL).skip(1) {
            assert_eq!(f.jf, 1);
        }
        for f in p.iter() {
            if f.k == SECCOMP_RET_TRACE {
                traced += 1;
            }
        }
        assert_eq!(traced, TRACED_SYSCALLS.len());
    }
}
