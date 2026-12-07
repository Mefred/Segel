extern "c" fn write(fd: c_int, data: [*]const u8, len: usize) isize;

const Writer = struct { fd: c_int };
const IoError = error{WriteFailed};

fn send(output: *const Writer, bytes: []const u8) IoError!void {
    const written = write(output.fd, bytes.ptr, bytes.len);
    if (written < 0 or @as(usize, @intCast(written)) != bytes.len) return error.WriteFailed;
}
fn relay(source: *Writer, first: []const u8, second: []const u8) IoError!void {
    const output = source.*;
    source.fd = -1;
    try send(&output, first);
    try send(&output, second);
}
pub fn main() u8 {
    var output = Writer{ .fd = 1 };
    relay(&output, "AB", "CD") catch return 3;
    return 0;
}
