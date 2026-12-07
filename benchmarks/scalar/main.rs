fn main() -> std::process::ExitCode {
    let mut hash = 1_u32;
    for i in 0..12_000_000 {
        hash ^= hash << 13;
        hash ^= hash >> 17;
        hash ^= hash << 5;
        hash = hash.wrapping_add(i);
    }
    if hash == 3_070_329_351 { std::process::ExitCode::SUCCESS }
    else { std::process::ExitCode::FAILURE }
}
