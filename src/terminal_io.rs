//! Synchronous terminal I/O helpers.
//!
//! Port of `cli/src/utils/terminal-io.ts`.

use std::ffi::CString;
use std::io;
use std::os::unix::io::RawFd;

/// Write every byte to an open file descriptor.
pub fn write_file_descriptor_sync(fd: RawFd, value: &str) -> bool {
    let bytes = value.as_bytes();
    let mut offset = 0usize;
    while offset < bytes.len() {
        let written = unsafe {
            libc::write(
                fd,
                bytes[offset..].as_ptr().cast::<libc::c_void>(),
                bytes.len() - offset,
            )
        };
        if written <= 0 {
            if written < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return false;
        }
        offset += written as usize;
    }
    true
}

/// Report a fatal error without relying on async logging or console capture.
pub fn report_fatal_error_sync(label: &str, error: &str, stderr_fd: RawFd) {
    let line = format!("{label}: {error}\n");
    if !write_file_descriptor_sync(stderr_fd, &line) {
        eprintln!("{label}: {error}");
    }
}

/// Write terminal control bytes synchronously to the controlling terminal.
pub fn write_terminal_control_sync(value: &str, tty_path: &str) -> bool {
    let Ok(path) = CString::new(tty_path) else {
        return false;
    };
    let fd = unsafe { libc::open(path.as_ptr(), libc::O_WRONLY) };
    if fd < 0 {
        return false;
    }
    let result = write_file_descriptor_sync(fd, value);
    unsafe { libc::close(fd) };
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_to_missing_tty_returns_false() {
        assert!(!write_terminal_control_sync("x", "/nonexistent/tty"));
    }
}
