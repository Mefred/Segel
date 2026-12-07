use std::ffi::{c_int, c_void};
use std::io::{self, StdoutLock};
use std::os::fd::AsRawFd;
use std::process::ExitCode;

unsafe extern "C" {
    fn write(fd: c_int, bytes: *const c_void, count: usize) -> isize;
}
fn send(output: &mut StdoutLock<'_>, bytes: &[u8]) -> io::Result<()> {
    let written = unsafe { write(output.as_raw_fd(), bytes.as_ptr().cast(), bytes.len()) };
    if written < 0 { return Err(io::Error::last_os_error()); }
    if written as usize != bytes.len() {
        return Err(io::Error::from(io::ErrorKind::WriteZero));
    }
    Ok(())
}
fn relay(mut output: StdoutLock<'_>, first: &[u8], second: &[u8]) -> io::Result<()> {
    send(&mut output, first)?;
    send(&mut output, second)
}
fn main() -> ExitCode {
    let output = io::stdout().lock();
    match relay(output, b"AB", b"CD") {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::from(3),
    }
}
