// Reference implementation of Segel's examples/bits.sg in Rust.
// Population count of a 32-bit word by scanning each bit. main() returns the
// sum of popcounts for 0, 1, 255, 4294967295, 305419896 = 0+1+8+32+13 = 54.

fn popcount(value: u32) -> u32 {
    let mut count = 0u32;
    let mut v = value;
    let mut i = 0u32;
    while i < 32u32 {
        if v & 1u32 == 1u32 {
            count = count + 1u32;
        }
        v = v >> 1u32;
        i = i + 1u32;
    }
    count
}

fn main() {
    let mut total = 0u32;
    total = total + popcount(0u32);
    total = total + popcount(1u32);
    total = total + popcount(255u32);
    total = total + popcount(4294967295u32);
    total = total + popcount(305419896u32);
    std::process::exit(total as i32);
}
