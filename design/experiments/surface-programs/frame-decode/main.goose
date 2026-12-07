enum DecodeError { ok, truncated, bad_tag }
fn at(bytes: const u8[:], index: i64) -> u32, DecodeError {
    if index >= bytes.len { return 0, DecodeError.truncated; }
    return bytes[index], DecodeError.ok;
}
fn decode(bytes: const u8[:]) -> u32, DecodeError {
    let tag, tag_error = at(bytes, 0);
    if tag_error != DecodeError.ok { return 0, tag_error; }
    if tag != 7 { return 0, DecodeError.bad_tag; }
    let low, low_error = at(bytes, 1);
    if low_error != DecodeError.ok { return 0, low_error; }
    let high, high_error = at(bytes, 2);
    if high_error != DecodeError.ok { return 0, high_error; }
    return low | (high << 8), DecodeError.ok;
}
fn classify(bytes: const u8[:]) -> u32 {
    let value, error = decode(bytes);
    if error == DecodeError.truncated { return 65536; }
    if error == DecodeError.bad_tag { return 65537; }
    return value;
}
fn main() {
    let good: u8[3] = [7, 52, 18];
    let short: u8[1] = [7];
    let invalid: u8[1] = [8];
    let empty: const u8[:] = "";
    assert(classify(good) == 4660 && classify(short) == 65536);
    assert(classify(invalid) == 65537 && classify(empty) == 65536);
}
