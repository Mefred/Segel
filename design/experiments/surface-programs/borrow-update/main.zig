const assert = @import("std").debug.assert;
const Counter = struct { value: u32, limit: u32 };

fn accepts(counter: *const Counter, delta: u32) bool {
    return delta <= counter.limit - counter.value;
}
fn bump(counter: *Counter, delta: u32) void {
    counter.value += delta;
}
fn update(counter: *Counter, delta: u32) bool {
    const view: *const Counter = counter;
    if (!accepts(view, delta)) return false;
    bump(counter, delta);
    return true;
}
pub fn main() void {
    var counter = Counter{ .value = 8, .limit = 10 };
    assert(update(&counter, 2));
    assert(!update(&counter, 1));
    assert(counter.value == 10);
}
