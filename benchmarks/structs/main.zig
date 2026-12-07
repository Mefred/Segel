const Route = struct { port: usize, priority: u16 };
const Update = struct { route: Route, bytes: u16 };
const Counter = struct { amount: u32 = 0, priority: u16 = 0, seen: bool = false };

fn decode(word: u16) Update {
    return .{ .route = .{ .port = word >> 12, .priority = (word >> 10) & 3 }, .bytes = word & 1023 };
}

fn run(table: []Counter) usize {
    var word: u16 = 0;
    var accepted: usize = 0;
    for (0..2000000) |_| {
        word +%= 73;
        const update = decode(word);
        const port = update.route.port;
        if (port >= table.len) continue;
        table[port].amount += update.bytes;
        table[port].priority = update.route.priority;
        table[port].seen = true;
        accepted += 1;
    }
    return accepted;
}

pub fn main() u8 {
    var table: [8]Counter = undefined;
    for (&table) |*row| row.* = .{};
    const accepted = run(&table);
    const expected = [_]u32{63943720, 63943052, 63949531, 63939662, 63949210, 63938317, 63946845, 63939016};
    const priorities = [_]u16{3, 3, 3, 3, 3, 3, 3, 3};
    if (accepted != 1000092) return 1;
    for (table, expected, priorities) |row, count, priority| {
        if (!row.seen or row.amount != count or row.priority != priority) return 1;
    }
    return 0;
}
