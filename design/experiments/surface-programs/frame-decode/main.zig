const assert = @import("std").debug.assert;
const DecodeError = error{ Truncated, BadTag };

fn at(bytes: []const u8, index: usize) DecodeError!u32 {
    if (index >= bytes.len) return error.Truncated;
    return bytes[index];
}
fn decode(bytes: []const u8) DecodeError!u32 {
    const tag = try at(bytes, 0);
    if (tag != 7) return error.BadTag;
    const low = try at(bytes, 1);
    const high = try at(bytes, 2);
    return low | (high << 8);
}
fn classify(bytes: []const u8) u32 {
    return decode(bytes) catch |err| switch (err) {
        error.Truncated => 65536,
        error.BadTag => 65537,
    };
}
pub fn main() void {
    assert(classify(&.{ 7, 52, 18 }) == 4660);
    assert(classify(&.{7}) == 65536);
    assert(classify(&.{8}) == 65537);
    assert(classify(&.{}) == 65536);
}
