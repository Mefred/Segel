// Reference implementation of Segel's examples/search.sg in Rust.
// Binary search over a sorted slice; returns index of `key` or length when
// absent. main() returns search(23) + search(99) = 4 + 10 = 14.

fn search(data: &[i32], key: i32) -> i32 {
    let mut lo: usize = 0;
    let mut hi: usize = data.len();
    let mut found: usize = data.len();
    while lo < hi {
        let mid = (lo + hi) / 2;
        if data[mid] == key {
            found = mid;
            break;
        } else if data[mid] < key {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    found as i32
}

fn main() {
    let sorted: [i32; 10] = [3, 8, 13, 18, 23, 28, 33, 38, 43, 48];
    std::process::exit((search(&sorted, 23) + search(&sorted, 99)) as i32);
}
