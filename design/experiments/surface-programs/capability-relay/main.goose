extern fn write(fd: i32, bytes: const u8&, count: i64) -> i64;

struct Writer { fd: i32 }
fn send(output: const Writer&, bytes: const u8[:]) -> bool {
    if bytes.len == 0 { return true; }
    return write(output.fd, bytes[0], bytes.len) == bytes.len;
}
fn relay(output: Writer, first: const u8[:], second: const u8[:]) -> bool {
    return send(output, first) && send(output, second);
}
fn main() {
    let output = Writer { fd: 1 };
    if !relay(output, "AB", "CD") { exit(3); }
}
