// Reference implementation of Segel's examples/bits.sg in C.
// Population count of a 32-bit word by scanning each bit. main() returns the
// sum of popcounts for 0, 1, 255, 4294967295, 305419896 = 0+1+8+32+13 = 54.
#include <stdint.h>

static uint32_t popcount(uint32_t value) {
    uint32_t count = 0;
    uint32_t v = value;
    uint32_t i = 0;
    while (i < 32u) {
        if ((v & 1u) == 1u) {
            count = count + 1u;
        }
        v = v >> 1u;
        i = i + 1u;
    }
    return count;
}

int main(void) {
    uint32_t total = 0;
    total = total + popcount(0u);
    total = total + popcount(1u);
    total = total + popcount(255u);
    total = total + popcount(4294967295u);
    total = total + popcount(305419896u);
    return (int)total;
}
