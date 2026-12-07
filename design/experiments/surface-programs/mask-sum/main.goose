fn mask(value: u32) -> u32 { ((value << 1) & 255) ^ 165 }
fn transform(data: u32[:]) -> u32 {
    var sum: u32 = 0;
    for &slot in data {
        let value = mask(slot);
        slot = value;
        sum += value;
    }
    return sum;
}
fn main() {
    var data: u32[4] = [1, 2, 128, 255];
    assert(transform(data) == 584);
    assert(data[0] == 167 && data[1] == 161 && data[2] == 165 && data[3] == 91);
}
