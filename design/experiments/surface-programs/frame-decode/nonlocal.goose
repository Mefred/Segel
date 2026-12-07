enum DecodeError { ok, truncated, bad_tag }
fn at(bytes: const u8[:], index: i64) -> u32 {
    if index >= bytes.len { return 0, DecodeError.truncated from decode; }
    return bytes[index];
}
fn decode(bytes: const u8[:]) -> u32, DecodeError {
    let tag = at(bytes, 0);
    if tag != 7 { return 0, DecodeError.bad_tag; }
    let low = at(bytes, 1);
    let high = at(bytes, 2);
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
