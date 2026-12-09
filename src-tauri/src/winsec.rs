//! Windows: who is at the other end of a named pipe, and pipes only this user can open. Pipe
//! names are machine-wide, so on a shared (RDS) computer another user could create or open one.

use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
use windows_sys::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows_sys::Win32::Security::{EqualSid, GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER};
use windows_sys::Win32::System::Pipes::{GetNamedPipeClientProcessId, GetNamedPipeServerProcessId};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};

/// TOKEN_USER of a process, in a u64 buffer (pointer-aligned).
unsafe fn token_user(process: HANDLE) -> Option<Vec<u64>> {
    let mut token: HANDLE = std::ptr::null_mut();
    if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
        return None;
    }
    let mut len = 0u32;
    GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len);
    let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
    let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32, &mut len);
    CloseHandle(token);
    (ok != 0).then_some(buf)
}

/// The process `pid` runs as this user.
fn process_is_current_user(pid: u32) -> bool {
    // SAFETY: plain Win32 calls on handles we own or that the OS gives us; every handle opened
    // here is closed; the TOKEN_USER buffers outlive the SID pointers read from them.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let other = token_user(process);
        CloseHandle(process);
        let me = token_user(GetCurrentProcess());
        match (other, me) {
            (Some(a), Some(b)) => {
                let a = &*(a.as_ptr() as *const TOKEN_USER);
                let b = &*(b.as_ptr() as *const TOKEN_USER);
                EqualSid(a.User.Sid, b.User.Sid) != 0
            }
            _ => false,
        }
    }
}

/// The server end of this pipe runs as this user.
pub fn pipe_server_is_current_user(pipe: std::os::windows::io::RawHandle) -> bool {
    let mut pid = 0u32;
    // SAFETY: `pipe` is an open pipe handle; `pid` is a valid out pointer.
    if unsafe { GetNamedPipeServerProcessId(pipe as HANDLE, &mut pid) } == 0 {
        return false;
    }
    process_is_current_user(pid)
}

/// The client end of this pipe runs as this user.
pub fn pipe_client_is_current_user(pipe: std::os::windows::io::RawHandle) -> bool {
    let mut pid = 0u32;
    // SAFETY: `pipe` is an open, connected pipe handle; `pid` is a valid out pointer.
    if unsafe { GetNamedPipeClientProcessId(pipe as HANDLE, &mut pid) } == 0 {
        return false;
    }
    process_is_current_user(pid)
}

/// This user's SID as text ("S-1-5-21-...").
pub fn current_user_sid() -> Option<String> {
    // SAFETY: the TOKEN_USER buffer outlives the SID pointer; the string ConvertSidToStringSidW
    // allocates is read up to its NUL and freed with LocalFree.
    unsafe {
        let me = token_user(GetCurrentProcess())?;
        let tu = &*(me.as_ptr() as *const TOKEN_USER);
        let mut s: *mut u16 = std::ptr::null_mut();
        if ConvertSidToStringSidW(tu.User.Sid, &mut s) == 0 || s.is_null() {
            return None;
        }
        let mut n = 0;
        while *s.add(n) != 0 {
            n += 1;
        }
        let out = String::from_utf16_lossy(std::slice::from_raw_parts(s, n));
        LocalFree(s.cast());
        out.starts_with("S-").then_some(out)
    }
}

/// Security attributes that give this user (and nobody else) full access to a new pipe.
pub struct UserOnly {
    sd: PSECURITY_DESCRIPTOR,
    pub attrs: SECURITY_ATTRIBUTES,
}

// SAFETY: the descriptor is owned by this value, never mutated after creation, and only read by
// the system when a pipe instance is created.
unsafe impl Send for UserOnly {}
unsafe impl Sync for UserOnly {}

impl UserOnly {
    pub fn new(sid: &str) -> Option<Box<Self>> {
        if !sid.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return None;
        }
        // Protected DACL: only this SID, generic all (no inheritance, no Everyone read).
        let sddl: Vec<u16> = format!("D:P(A;;GA;;;{sid})").encode_utf16().chain(Some(0)).collect();
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: `sddl` is NUL-terminated; `sd` receives a LocalAlloc'd descriptor freed in Drop.
        let ok = unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) };
        if ok == 0 || sd.is_null() {
            return None;
        }
        Some(Box::new(UserOnly {
            sd,
            attrs: SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd, bInheritHandle: 0 },
        }))
    }
}

impl Drop for UserOnly {
    fn drop(&mut self) {
        // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
        unsafe { LocalFree(self.sd) };
    }
}
