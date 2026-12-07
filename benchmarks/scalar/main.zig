pub fn main() u8 {
    var hash: u32 = 1;
    var i: u32 = 0;
    while (i < 12_000_000) : (i += 1) {
        hash ^= hash << 13;
        hash ^= hash >> 17;
        hash ^= hash << 5;
        hash +%= i;
    }
    return if (hash == 3_070_329_351) 0 else 1;
}
