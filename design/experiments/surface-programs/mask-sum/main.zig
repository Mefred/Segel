const assert = @import("std").debug.assert;

fn mask(value: u32) u32 {
    return ((value << 1) & 255) ^ 165;
}
fn transform(data: []u32) u32 {
    var sum: u32 = 0;
    for (data) |*slot| {
        const value = mask(slot.*);
        slot.* = value;
        sum += value;
    }
    return sum;
}
pub fn main() void {
    var data = [_]u32{ 1, 2, 128, 255 };
    assert(transform(&data) == 584);
    assert(data[0] == 167 and data[1] == 161 and data[2] == 165 and data[3] == 91);
}
