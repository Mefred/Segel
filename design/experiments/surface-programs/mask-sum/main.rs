fn mask(value: u32) -> u32 {
    ((value << 1) & 255) ^ 165
}
fn transform(data: &mut [u32]) -> u32 {
    let mut sum = 0;
    for slot in data {
        let value = mask(*slot);
        *slot = value;
        sum += value;
    }
    sum
}
fn main() {
    let mut data = [1, 2, 128, 255];
    assert_eq!(transform(&mut data), 584);
    assert_eq!(data, [167, 161, 165, 91]);
}
