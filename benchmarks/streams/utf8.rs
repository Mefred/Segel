use std::io::{self, Read};

fn validate(mut input: impl Read) -> i32 {
    let mut window = [0_u8; 1024];
    let mut trailing = 0;
    loop {
        let received = match input.read(&mut window[trailing..]) {
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return 3,
        };
        let end = trailing + received;
        let at = match std::str::from_utf8(&window[..end]) {
            Ok(_) => end,
            Err(error) if error.error_len().is_some() => return 1,
            Err(error) => error.valid_up_to(),
        };
        if received == 0 {
            return if at == end { 0 } else { 2 };
        }
        trailing = end - at;
        window.copy_within(at..end, 0);
    }
}

fn main() {
    std::process::exit(validate(io::stdin().lock()));
}
