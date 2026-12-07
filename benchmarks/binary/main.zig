const SIZE = 8192;
const ROUNDS = 4096;

const Summary = struct { total: u32, count: u32, mix: u32 };

fn loadLe16(data: []const u8, offset: usize) u16 {
    return @as(u16, data[offset]) | (@as(u16, data[offset + 1]) << 8);
}

fn loadLe32(data: []const u8, offset: usize) u32 {
    return @as(u32, data[offset]) |
        (@as(u32, data[offset + 1]) << 8) |
        (@as(u32, data[offset + 2]) << 16) |
        (@as(u32, data[offset + 3]) << 24);
}

fn loadBe32(data: []const u8, offset: usize) u32 {
    return (@as(u32, data[offset]) << 24) |
        (@as(u32, data[offset + 1]) << 16) |
        (@as(u32, data[offset + 2]) << 8) |
        @as(u32, data[offset + 3]);
}

fn rotl32(value: u32, count: u32) u32 {
    const shift = count & 31;
    return if (shift == 0) value else (value << @intCast(shift)) | (value >> @intCast(32 - shift));
}

fn fill(data: []u8) void {
    for (data, 0..) |*byte, i| {
        byte.* = @intCast((i * 37 + i / 16) & 255);
    }
}

fn parse(data: []const u8, rounds: usize) Summary {
    var summary = Summary{ .total = 0, .count = 0, .mix = 0 };
    for (0..rounds) |_| {
        var offset: usize = 0;
        while (offset + 16 <= data.len) : (offset += 16) {
            const id = loadLe32(data, offset);
            const kind = data[offset + 4] & 7;
            const bytes = loadLe16(data, offset + 6);
            const word = loadBe32(data, offset + 8);
            const tail = loadLe16(data, offset + 12);
            if (kind < 4) {
                summary.total +%= id;
                summary.total +%= bytes;
                summary.mix +%= rotl32(word, tail & 31);
                summary.count += 1;
            } else if (kind == 4) {
                summary.total +%= tail;
            }
        }
    }
    return summary;
}

pub fn main() u8 {
    var data: [SIZE]u8 = undefined;
    fill(&data);
    const summary = parse(&data, ROUNDS);
    if (summary.total != 3591372800) return 1;
    if (summary.count != 1048576) return 1;
    if (summary.mix != 2290089984) return 1;
    return 0;
}
