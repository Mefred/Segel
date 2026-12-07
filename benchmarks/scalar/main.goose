fn main() {
    var hash: u32 = 1;
    for i: u32 in 0..12000000 {
        hash ^= hash << 13;
        hash ^= hash >> 17;
        hash ^= hash << 5;
        hash += i;
    }
    if hash != 3070329351 { exit(1); }
}
