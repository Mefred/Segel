#[derive(Clone, Copy, Default)]
struct Counter {
    amount: u32,
    priority: u16,
    seen: bool,
}

struct Route {
    port: usize,
    priority: u16,
}

struct Update {
    route: Route,
    bytes: u16,
}

fn decode(word: u16) -> Update {
    Update {
        route: Route {
            port: usize::from(word >> 12),
            priority: word >> 10 & 3,
        },
        bytes: word & 1023,
    }
}

fn run(table: &mut [Counter]) -> usize {
    let mut word = 0_u16;
    let mut accepted = 0;
    for _ in 0..2_000_000 {
        word = word.wrapping_add(73);
        let update = decode(word);
        let Some(row) = table.get_mut(update.route.port) else { continue };
        row.amount += u32::from(update.bytes);
        row.priority = update.route.priority;
        row.seen = true;
        accepted += 1;
    }
    accepted
}

fn main() {
    let mut table = [Counter::default(); 8];
    let accepted = run(&mut table);
    let passed = accepted == 1000092
        && table.iter().zip([63943720, 63943052, 63949531, 63939662, 63949210, 63938317, 63946845, 63939016]).zip([3, 3, 3, 3, 3, 3, 3, 3]).all(|((row, count), priority)| {
            row.seen && row.amount == count && row.priority == priority
        });
    if !passed {
        std::process::exit(1);
    }
}
