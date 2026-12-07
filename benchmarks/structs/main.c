#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

struct Route { size_t port; uint16_t priority; };
struct Update { struct Route route; uint16_t bytes; };
struct Counter { uint32_t amount; uint16_t priority; bool seen; };

static struct Update decode(uint16_t word) {
    struct Update value = {{(size_t)(word >> 12), (uint16_t)((word >> 10) & 3)}, (uint16_t)(word & 1023)};
    return value;
}

static size_t run(struct Counter *table, size_t length) {
    uint16_t word = 0;
    size_t accepted = 0;
    for (uint32_t i = 0; i < 2000000; ++i) {
        word = (uint16_t)(word + 73);
        const struct Update update = decode(word);
        const size_t port = update.route.port;
        if (port >= length) continue;
        table[port].amount += update.bytes;
        table[port].priority = update.route.priority;
        table[port].seen = true;
        ++accepted;
    }
    return accepted;
}

int main(void) {
    struct Counter table[8] = {{0, 0, false}};
    const uint32_t expected[8] = {63943720, 63943052, 63949531, 63939662, 63949210, 63938317, 63946845, 63939016};
    const uint16_t priorities[8] = {3, 3, 3, 3, 3, 3, 3, 3};
    if (run(table, 8) != 1000092) return 1;
    for (size_t i = 0; i < 8; ++i) {
        if (!table[i].seen || table[i].amount != expected[i] || table[i].priority != priorities[i]) return 1;
    }
    return 0;
}
