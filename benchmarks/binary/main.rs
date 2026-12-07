const SIZE: usize = 8192;
const ROUNDS: usize = 4096;

struct Summary {
    total: u32,
    count: u32,
    mix: u32,
}

fn load_le16(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([data[offset], data[offset + 1]])
}

fn load_le32(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

fn load_be32(data: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

fn fill(data: &mut [u8]) {
    for (i, byte) in data.iter_mut().enumerate() {
        *byte = ((i * 37 + i / 16) & 255) as u8;
    }
}

fn parse(data: &[u8], rounds: usize) -> Summary {
    let mut summary = Summary {
        total: 0,
        count: 0,
        mix: 0,
    };
    for _ in 0..rounds {
        for offset in (0..=data.len() - 16).step_by(16) {
            let id = load_le32(data, offset);
            let kind = data[offset + 4] & 7;
            let bytes = load_le16(data, offset + 6);
            let word = load_be32(data, offset + 8);
            let tail = load_le16(data, offset + 12);
            if kind < 4 {
                summary.total = summary.total.wrapping_add(id).wrapping_add(u32::from(bytes));
                summary.mix = summary
                    .mix
                    .wrapping_add(word.rotate_left(u32::from(tail & 31)));
                summary.count += 1;
            } else if kind == 4 {
                summary.total = summary.total.wrapping_add(u32::from(tail));
            }
        }
    }
    summary
}

fn main() {
    let mut data = [0_u8; SIZE];
    fill(&mut data);
    let summary = parse(&data, ROUNDS);
    if summary.total != 3_591_372_800
        || summary.count != 1_048_576
        || summary.mix != 2_290_089_984
    {
        std::process::exit(1);
    }
}
