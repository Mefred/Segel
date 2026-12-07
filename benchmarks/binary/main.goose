struct Summary { total: u32, count: u32, mix: u32 }

fn load_le16(data: u8[:], offset: usize) -> u16 {
    return (data[offset] as! u16) | ((data[offset + 1] as! u16) << 8);
}

fn load_le32(data: u8[:], offset: usize) -> u32 {
    return (data[offset] as! u32) | ((data[offset + 1] as! u32) << 8) |
           ((data[offset + 2] as! u32) << 16) | ((data[offset + 3] as! u32) << 24);
}

fn load_be32(data: u8[:], offset: usize) -> u32 {
    return ((data[offset] as! u32) << 24) | ((data[offset + 1] as! u32) << 16) |
           ((data[offset + 2] as! u32) << 8) | (data[offset + 3] as! u32);
}

fn rotl32(value: u32, count: usize) -> u32 {
    let shift = (count & 31) as! u32;
    if shift == 0 { return value; }
    return (value << shift) | (value >> (32 - shift));
}

fn fill(data: u8[:]) {
    for i in 0..data.len {
        data[i] = ((i * 37 + i / 16) & 255) as! u8;
    }
}

fn parse(data: u8[:], rounds: usize) -> Summary {
    var total: u32 = 0;
    var count: u32 = 0;
    var mix: u32 = 0;
    for round in 0..rounds {
        var offset: usize = 0;
        while offset + 16 <= data.len {
            let id = load_le32(data, offset);
            let kind = data[offset + 4] & 7;
            let bytes = load_le16(data, offset + 6);
            let word = load_be32(data, offset + 8);
            let tail = load_le16(data, offset + 12);
            if kind < 4 {
                total += id + bytes;
                mix += rotl32(word, tail & 31);
                count += 1;
            } else if kind == 4 {
                total += tail;
            }
            offset += 16;
        }
    }
    return Summary { total: total, count: count, mix: mix };
}

fn main() {
    var data: u8[8192] = [0; 8192];
    fill(data);
    let summary = parse(data, 4096);
    if summary.total != 3591372800 { exit(1); }
    if summary.count != 1048576 { exit(1); }
    if summary.mix != 2290089984 { exit(1); }
}
