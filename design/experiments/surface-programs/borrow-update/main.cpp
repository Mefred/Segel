#include <cassert>
#include <cstdint>
#include <cstdlib>

struct Counter { std::uint32_t value, limit; };
static bool accepts(const Counter& counter, std::uint32_t delta) {
    if (counter.value > counter.limit) std::abort();
    return delta <= counter.limit - counter.value;
}
static void bump(Counter& counter, std::uint32_t delta) {
    if (UINT32_MAX - counter.value < delta) std::abort();
    counter.value += delta;
}
static bool update(Counter& counter, std::uint32_t delta) {
    const auto& view = counter;
    if (!accepts(view, delta)) return false;
    bump(counter, delta);
    return true;
}
int main() {
    Counter counter{8, 10};
    assert(update(counter, 2));
    assert(!update(counter, 1));
    assert(counter.value == 10);
}
