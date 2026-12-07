#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>

struct counter { uint32_t value, limit; };
static bool accepts(const struct counter *counter, uint32_t delta) {
    if (counter->value > counter->limit) abort();
    return delta <= counter->limit - counter->value;
}
static void bump(struct counter *counter, uint32_t delta) {
    if (UINT32_MAX - counter->value < delta) abort();
    counter->value += delta;
}
static bool update(struct counter *counter, uint32_t delta) {
    const struct counter *view = counter;
    if (!accepts(view, delta)) return false;
    bump(counter, delta);
    return true;
}
int main(void) {
    struct counter counter = {8, 10};
    assert(update(&counter, 2));
    assert(!update(&counter, 1));
    assert(counter.value == 10);
}
