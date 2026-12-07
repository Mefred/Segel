use std::{ffi::c_int, io, process::ExitCode};

unsafe extern "C" {
    fn read(fd: c_int, bytes: *mut u8, capacity: usize) -> isize;
    fn write(fd: c_int, bytes: *const u8, count: usize) -> isize;
}

fn status() -> u8 {
    match io::Error::last_os_error().raw_os_error() {
        Some(1 | 13) => 1,
        Some(4) => 2,
        Some(11) => 3,
        Some(9 | 32) => 4,
        _ => 5,
    }
}

fn filter() -> u8 {
    let mut data = [0u8; 16384];
    loop {
        // The slice bounds the write into initialized storage.
        let used = unsafe { read(0, data.as_mut_ptr(), data.len()) };
        if used < 0 {
            match status() {
                2 => continue,
                other => return other,
            }
        }
        if used == 0 {
            return 0;
        }
        let mut remaining = &mut data[..used as usize];
        remaining.make_ascii_uppercase();
        while !remaining.is_empty() {
            // The slice bounds the provider's read of the unwritten bytes.
            let n = unsafe { write(1, remaining.as_ptr(), remaining.len()) };
            if n < 0 {
                match status() {
                    2 => continue,
                    other => return other,
                }
            }
            if n == 0 {
                return 3;
            }
            remaining = &mut remaining[n as usize..];
        }
    }
}

fn main() -> ExitCode {
    // Rust's Unix startup ignores SIGPIPE so a closed output returns EPIPE.
    ExitCode::from(filter())
}
