enum DecodeError { Truncated, BadTag }

fn at(bytes: &[u8], index: usize) -> Result<u32, DecodeError> {
    bytes.get(index).copied().map(u32::from).ok_or(DecodeError::Truncated)
}
fn decode(bytes: &[u8]) -> Result<u32, DecodeError> {
    let tag = at(bytes, 0)?;
    if tag != 7 { return Err(DecodeError::BadTag); }
    let low = at(bytes, 1)?;
    let high = at(bytes, 2)?;
    Ok(low | (high << 8))
}
fn classify(bytes: &[u8]) -> u32 {
    match decode(bytes) {
        Ok(value) => value,
        Err(DecodeError::Truncated) => 65536,
        Err(DecodeError::BadTag) => 65537,
    }
}
fn main() {
    assert_eq!(classify(&[7, 52, 18]), 4660);
    assert_eq!(classify(&[7]), 65536);
    assert_eq!(classify(&[8]), 65537);
    assert_eq!(classify(&[]), 65536);
}
