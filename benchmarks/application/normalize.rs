// Same chunking, doubling policy, logical heap budget and observable output.
use std::io::{Read, Write};

fn allocate(n: usize) -> Result<Vec<u8>, i32> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(n).map_err(|_| 4)?;
    bytes.resize(n, 0);
    Ok(bytes)
}

fn normalize() -> Result<(), i32> {
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    let mut data = allocate(128)?;
    let mut used = 0;
    let mut chunk = [0; 128];
    loop {
        let mut count = 0;
        while count < chunk.len() {
            let n = input.read(&mut chunk[count..]).map_err(|_| 3)?;
            if n == 0 {
                break;
            }
            count += n;
        }
        if count == 0 {
            break;
        }
        let needed = used + count;
        if needed > 4096 {
            return Err(2);
        }
        if needed > data.len() {
            let capacity = data.len() * 2;
            if capacity + data.len() + 16 > 6160 {
                return Err(4);
            }
            let mut next = allocate(capacity)?;
            next[..used].copy_from_slice(&data[..used]);
            data = next;
        }
        data[used..needed].copy_from_slice(&chunk[..count]);
        used = needed;
    }
    let text = std::str::from_utf8(&data[..used]).map_err(|_| 1)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for part in text.as_bytes().chunks(256) {
        output.write_all(part).map_err(|_| 3)?;
    }
    if !text.is_empty() && !text.ends_with('\n') {
        output.write_all(b"\n").map_err(|_| 3)?;
    }
    output.flush().map_err(|_| 3)
}

fn main() {
    if let Err(status) = normalize() {
        std::process::exit(status);
    }
}
