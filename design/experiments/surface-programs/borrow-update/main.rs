struct Counter { value: u32, limit: u32 }

fn accepts(counter: &Counter, delta: u32) -> bool {
    delta <= counter.limit - counter.value
}
fn bump(counter: &mut Counter, delta: u32) {
    counter.value += delta;
}
fn update(counter: &mut Counter, delta: u32) -> bool {
    let view = &*counter;
    if !accepts(view, delta) { return false; }
    bump(counter, delta);
    true
}
fn main() {
    let mut counter = Counter { value: 8, limit: 10 };
    assert!(update(&mut counter, 2));
    assert!(!update(&mut counter, 1));
    assert_eq!(counter.value, 10);
}
