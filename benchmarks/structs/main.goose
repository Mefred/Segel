struct Route { port: u64, priority: u16 }
struct Update { route: Route, bytes: u16 }
struct Counter { amount: u32, priority: u16, seen: bool }

fn decode(word: u16) -> Update {
    return Update { route: Route { port: word >> 12, priority: (word >> 10) & 3 },
                    bytes: word & 1023 };
}

fn run(table: Counter[:]) -> u64 {
    var word: u16 = 0;
    var accepted: u64 = 0;
    for i in 0..2000000 {
        word += 73;
        let update = decode(word);
        let port = update.route.port;
        if port >= table.len { continue; }
        table[port].amount += update.bytes;
        table[port].priority = update.route.priority;
        table[port].seen = true;
        accepted += 1;
    }
    return accepted;
}

fn main() {
    var table: Counter[8] = [Counter { amount:0, priority:0, seen:false }; 8];
    let expected: u32[8] = [63943720, 63943052, 63949531, 63939662, 63949210, 63938317, 63946845, 63939016];
    let priorities: u16[8] = [3, 3, 3, 3, 3, 3, 3, 3];
    if run(table) != 1000092 { exit(1); }
    for i in 0..8 {
        if !table[i].seen || table[i].amount != expected[i] || table[i].priority != priorities[i] {
            exit(1);
        }
    }
}
